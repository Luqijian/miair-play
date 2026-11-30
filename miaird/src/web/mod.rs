//! P6：WebUI 后端（axum REST + SSE + 静态托管），对齐 `webui/src/data/mock.ts` 契约。
//!
//! P10 重构：状态与事件收进 `state.rs`（AppState 只读聚合）与 `events.rs`
//! （EventBus），本文件只保留路由/处理器——读聚合与控制下发。
//!
//! - `GET /api/dashboard`：一次返回全部页面数据（真实实例、运行时事件、日志、WAV 捕获）
//! - `GET /api/events`：SSE 心跳，前端收到后刷新 dashboard
//! - `GET /api/health`：健康检查
//! - `/`、`/assets/*`：托管 `webui/dist` 构建产物
//!
//! 日志通过 `WebLogger` 包裹 env_logger，把每条真实日志同步进环形缓冲，
//! 所以诊断页看到的就是容器日志，不是伪造数据。

mod events;
mod state;

pub use state::{
    capture_enabled, init, media_info, note_output_activity, note_pcm_activity, push_log,
    report_peak, saved_settings, saved_string, saved_u16, set_capture_enabled, set_media_info,
    set_media_position, set_output_active, set_session, state, emit, InstanceConfig, MediaInfo,
    AppState, OutputGuard, WebLogger,
};

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use serde_json::{json, Value};

use state::mmss;

/// 立即重发 mDNS/5355 公告 + 触发一轮局域网发现刷新（WebUI「重新发现设备」）。
async fn rediscover() -> Json<Value> {
    let instances = crate::discovery::lan5355::trigger_rediscover();
    let found = crate::discovery::airplay_browse::refresh_once().await;
    emit(
        "info",
        "已重新宣告虚拟音箱",
        &format!("{instances} 个实例发送公告，本轮发现 {found} 台 AirPlay 音箱"),
    );
    Json(json!({"ok": true, "instances": instances, "discovered": found}))
}

// ---------------------------------------------------------------------------
// 设备控制（自动模式）：桥接列表 = 发现结果镜像。
// GET  /api/devices  → 当前发现到的设备 + 各自偏好（启用/模式/重命名/虚拟IP）
// PUT  /api/devices  → 只接受当前发现列表里的 key，改偏好后立即差量生效
// 不提供新增/删除：目标由 mDNS 自动发现，与物理设备一一对应。
// ---------------------------------------------------------------------------

fn control_port() -> u16 {
    std::env::var("MIAIR_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .or_else(|| saved_u16("controlPort"))
        .unwrap_or(8899)
}

fn device_view_json(view: &crate::devices::DeviceView) -> Value {
    json!({
        "key": view.key,
        "name": view.name,
        "discoveredName": view.discovered_name,
        "renamed": view.name != view.discovered_name,
        "mode": view.mode,
        "modePref": view.mode_pref,
        "enabled": view.enabled,
        "virtualIp": view.virtual_ip,
        "target": view.target,
        "ip": view.ip,
        "port": view.port,
        // 原生米联设备（仅标注；AirPlay 桥接照常）
        "native": view.native,
        // 协议提示：aircast / airplay1 / airplay2 / airplay2+raop
        "protocolHint": view.protocol_hint,
        "probe": view.probe,
        // 设备已在发现列表内且探活通过，必然在线
        "online": true,
    })
}

async fn get_devices() -> Json<Value> {
    let (base, count) = crate::devices::pool();
    let views = crate::devices::views(control_port());
    Json(json!({
        "devices": views.iter().map(device_view_json).collect::<Vec<_>>(),
        "pool": { "base": base, "count": count },
    }))
}

/// 保存设备偏好并立即差量生效。body: {"devices": [{key, name?, mode?, enabled?}]}。
async fn put_devices(Json(body): Json<Value>) -> Json<Value> {
    let items: Vec<Value> = body
        .get("devices")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return Json(json!({"ok": false, "error": "devices 字段缺失或为空"}));
    }
    let (base, count) = crate::devices::pool();
    let (desired, views, warnings) = crate::devices::apply_prefs(&items, control_port());
    let (started, stopped, restarted) = crate::instance::global().apply_desired(desired).await;
    for warning in &warnings {
        emit("warn", "桥接提示", warning);
    }
    emit(
        "info",
        "桥接设置已更新",
        &format!("池 {base}/{count} · 启动 {started} 停止 {stopped} 重启 {restarted}"),
    );
    Json(json!({
        "ok": true,
        "devices": views.iter().map(device_view_json).collect::<Vec<_>>(),
        "applied": {"started": started, "stopped": stopped, "restarted": restarted},
    }))
}

async fn capture_stop() -> Json<Value> {
    set_capture_enabled(false);
    emit(
        "warn",
        "已停止 WAV 捕获",
        "音频转发不受影响；诊断页不再新增 capture 文件",
    );
    Json(json!({"ok": true, "captureEnabled": false}))
}

async fn capture_start() -> Json<Value> {
    set_capture_enabled(true);
    emit("info", "已恢复 WAV 捕获", "新的投送会话会继续落盘 capture 文件");
    Json(json!({"ok": true, "captureEnabled": true}))
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

fn device_id(address: &str) -> String {
    let last = address.rsplit('.').next().unwrap_or("0");
    let octet: u8 = last.parse().unwrap_or(0);
    let generation: u8 = std::env::var("MIAIR_ID_GEN")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    format!("A950{generation:02X}{octet:02X}")
}

fn scan_captures() -> Vec<Value> {
    let mut entries = Vec::new();
    let Ok(dir) = std::fs::read_dir("/data") else {
        return entries;
    };
    let mut files: Vec<_> = dir
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with("capture-") && name.ends_with(".wav")
        })
        .collect();
    files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
    files.reverse();
    for file in files.into_iter().take(8) {
        let Ok(meta) = file.metadata() else { continue };
        let name = file.file_name().to_string_lossy().to_string();
        let size = meta.len();
        // 44B 头：占位头全零时按裸 PCM 处理；RIFF 头读 data 长度。
        let mut header = [0u8; 44];
        let data_bytes = match std::fs::File::open(file.path()) {
            Ok(mut f) => {
                use std::io::Read;
                let _ = f.read_exact(&mut header);
                if &header[..4] == b"RIFF" {
                    u32::from_le_bytes(header[40..44].try_into().unwrap()) as u64
                } else {
                    size.saturating_sub(44)
                }
            }
            Err(_) => size.saturating_sub(44),
        };
        // 抽样扫描峰值（前 1MB）
        let peak = sample_peak(&file.path(), 44, data_bytes);
        let seconds = data_bytes as f64 / (48_000.0 * 4.0);
        let verdict = if seconds >= 3.0 && peak >= 1000 { "PASS" } else { "FAIL" };
        entries.push(json!({
            "name": name,
            "sizeMb": (size as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "seconds": (seconds * 10.0).round() / 10.0,
            "peak": peak,
            "verdict": verdict,
        }));
    }
    entries
}

fn sample_peak(path: &Path, skip: u64, total: u64) -> i32 {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return 0 };
    if f.seek(SeekFrom::Start(skip)).is_err() {
        return 0;
    }
    let limit = total.min(1024 * 1024) as usize;
    let mut buf = vec![0u8; limit];
    let Ok(n) = f.read(&mut buf) else { return 0 };
    let mut peak = 0i32;
    for pair in buf[..n].chunks_exact(4) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as i32;
        peak = peak.max(sample.abs());
    }
    peak
}

fn clock() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let local = (secs + 8 * 3600) % 86_400;
    format!("{:02}:{:02}:{:02}", local / 3600, (local % 3600) / 60, local % 60)
}

async fn dashboard(State(app): State<Arc<AppState>>) -> Json<Value> {
    let configs = app
        .configs
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    let speakers: Vec<Value> = configs
        .iter()
        .map(|c| {
            let target = c.ap2_target.clone().unwrap_or_default();
            json!({
                "id": device_id(&c.address),
                "name": c.name,
                "address": c.address,
                "port": c.port,
                // P13 修复：online 不再只看控制通道 sessions（手机握手），
                // 必须同时有真实输出任务活着才算"在线"。
                "online": app.bus.sessions() > 0 && app.bus.outputs_alive() > 0,
                "target": target,
                // 目标带 classic:// 前缀 = Classic RAOP，其余按 AP2 直推
                "mode": if target.starts_with("classic://") { "classic" } else { "ap2" },
                "sessions": app.bus.sessions(),
                // 诚实信号：控制腿会话数 vs 真实输出任务数，分开呈现。
                "controlSessions": app.bus.sessions(),
                "outputAlive": app.bus.outputs_alive(),
            })
        })
        .collect();

    // 发现快照的 (ip,port)→online：目标标注用真实发现状态，不再恒真。
    let discovered_online: std::collections::HashSet<(String, u16)> =
        crate::discovery::airplay_browse::snapshot()
            .iter()
            .filter(|d| d.online)
            .map(|d| (d.ip.clone(), d.port))
            .collect();
    let mut targets: Vec<Value> = Vec::new();
    for c in &configs {
        let Some(spec) = &c.ap2_target else { continue };
        // `classic://` 走 AirPlay 1 / RAOP，其余按 AirPlay 2 直推。
        // P13 真机回归修复（2026-11-30）：此前只剥 `classic://`/`ap2://`，
        // `ap2std://`（P12 起的默认 AP2 写法）和 `auto://` 的 scheme 被留在
        // host 里 → `ap2std://192.168.50.2` 永远匹配不上发现快照的
        // `192.168.50.2` → AP2 目标在 WebUI 上恒离线、标签显示成 URL。
        let (mode, rest) = if let Some(rest) = spec.strip_prefix("classic://") {
            ("classic", rest)
        } else if let Some(rest) = spec.strip_prefix("ap2://") {
            ("ap2", rest)
        } else if let Some(rest) = spec.strip_prefix("ap2std://") {
            ("ap2", rest)
        } else if let Some(rest) = spec.strip_prefix("auto://") {
            // 前端契约 `mode: "ap2" | "classic"`，auto 按直推一类展示
            ("ap2", rest)
        } else {
            ("ap2", spec.as_str())
        };
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(5000)),
            None => (rest.to_string(), 5000),
        };
        if targets.iter().any(|t| t["host"] == host && t["port"] == port) {
            continue;
        }
        // 透传 Bonjour 服务实例名（真实音箱名），拿不到才回落到合成标签。
        let label = crate::discovery::airplay_names::cached_name(&host).unwrap_or_else(|| {
            if mode == "classic" {
                format!("Classic RAOP {host}:{port}")
            } else {
                format!("AirPlay2 接收端 {host}:{port}")
            }
        });
        targets.push(json!({
            "host": host,
            "port": port,
            "mode": mode,
            "label": label,
            // 真实在线状态 = mDNS 发现快照中该 host:port 当前在线
            "online": discovered_online.contains(&(host.clone(), port)),
            // 未实测 RTT，恒量 2ms 是假数据 → 置 null（前端显示 "—"）
            "latencyMs": Value::Null,
        }));
    }
    if targets.is_empty() {
        targets.push(json!({
            "host": "未配置", "port": 0, "mode": "classic",
            "label": "未配置音频输出目标", "online": false, "latencyMs": 0,
        }));
    }

    let sessions = app.bus.sessions();
    let since = app.bus.media_since();
    let elapsed = since.map(|s| s.elapsed().as_secs()).unwrap_or(0);
    let media = app
        .media_info
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let speaker_name = configs.first().map(|c| c.name.clone()).unwrap_or_default();
    // 有真实元数据就用真实值；单字段缺失按字段回落，绝不沿用上一首的残留。
    let (track, artist, album, duration_text, elapsed_secs, progress) = match &media {
        Some(m) if m.is_meaningful() => {
            let live = m.updated.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let mut pos = m.position_secs.saturating_add(live);
            if m.duration_secs > 0 {
                pos = pos.min(m.duration_secs);
            }
            let progress = if m.duration_secs > 0 {
                (pos as f64 / m.duration_secs as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (
                if m.title.is_empty() { "妙播实时投送".to_string() } else { m.title.clone() },
                if m.artist.is_empty() { speaker_name.clone() } else { m.artist.clone() },
                if m.album.is_empty() { "MiAirPlay 桥 · 实时音频".to_string() } else { m.album.clone() },
                if m.duration_secs > 0 { mmss(m.duration_secs) } else { "实时流".to_string() },
                pos,
                progress,
            )
        }
        _ => (
            if sessions > 0 { "妙播实时投送".to_string() } else { "暂无投送".to_string() },
            speaker_name.clone(),
            "MiAirPlay 桥 · 实时音频".to_string(),
            "实时流".to_string(),
            elapsed,
            if sessions > 0 { 0.35 } else { 0.0 },
        ),
    };
    let artwork_version = crate::artwork::version();
    let cover_url = if artwork_version > 0 {
        // 手机给的原始 URL 浏览器多半直接连不上（可能在手机侧私有端口），
        // 统一由后端代理，前端只认这一个地址。`e` 是进程启动时间戳：
        // 重启后 version 从 1 重新计数，若不带它浏览器会命中重启前同
        // URL 的缓存（实测撞出旧测试图）。
        let boot_epoch = app.started_at.elapsed().as_secs();
        format!("/api/artwork?v={artwork_version}&e={boot_epoch}")
    } else {
        media.as_ref().map(|m| m.cover_url.clone()).unwrap_or_default()
    };
    let now_playing = json!({
        "track": track,
        "artist": artist,
        "album": album,
        "targetSpeaker": speaker_name,
        "outputTarget": targets.first().map(|t| t["label"].clone()).unwrap_or(json!("—")),
        "elapsed": mmss(elapsed_secs),
        "duration": duration_text,
        "progress": progress,
        // P13 修复：元数据进度来自手机，即便无声也会走到 1.0。
        // playing 以"控制会话 + 真实输出任务"双条件为准，避免"已播完"假象。
        "playing": sessions > 0 && app.bus.outputs_alive() > 0,
        "outputAlive": app.bus.outputs_alive(),
        // 未实测码率，恒量 1411kbps 是假数据 → 置 null（前端显示 "—"）
        "bitrateKbps": Value::Null,
        "since": clock(),
        "sourceName": media.as_ref().map(|m| m.source_name.clone()).unwrap_or_default(),
        "coverUrl": cover_url,
    });

    let events = app.bus.events_json();
    let logs = app.bus.logs_json();

    let discovered: Vec<Value> = crate::discovery::airplay_browse::snapshot()
        .iter()
        .map(|d| {
            json!({
                "key": d.instance_key,
                "name": d.name,
                "ip": d.ip,
                "port": d.port,
                "mode": d.mode,
                "hint": d.hint,
                "native": d.native,
                "online": d.online,
                "lastSeen": d.last_seen,
            })
        })
        .collect();

    Json(json!({
        "speakers": speakers,
        "airplayTargets": targets,
        "discovered": discovered,
        "nowPlaying": now_playing,
        "activity": events,
        "logs": logs,
        "captures": scan_captures(),
        "meta": {
            "version": crate::VERSION,
            "uptimeSeconds": app.started_at.elapsed().as_secs(),
            "sessions": sessions,
            // P13 修复：分开暴露控制腿会话与真实输出任务，避免假健康。
            "controlSessions": sessions,
            "outputAlive": app.bus.outputs_alive(),
            "lastOutputSecondsAgo": app.bus.last_output().map(|s| s.elapsed().as_secs()),
            "pcmPeak": app.bus.pcm_peak(),
            "captureEnabled": capture_enabled(),
            "artworkVersion": artwork_version,
        },
    }))
}

/// 真实健康检查：进程存活（handler 能执行即存活）+ Web 端口已绑定（进入
/// handler 即意味着 listener 已 accept）+ 最近 PCM 活动时间（media_since 有
/// 记录才给，没有返回 null——不再伪造恒真状态）。
/// P13：组时间线快照（客观同步验收数据源）。
///
/// 返回每个投送组（组键=手机 IP）的 TIME_OFFSET 提交、成员播放截止时刻、
/// 首输出同步误差与组代次。`skew_max_abs_us` / `skew_spread_us` 是
/// 「2–3 台设备同时播放」验收要记录的客观指标。
async fn group_state() -> Json<Value> {
    Json(crate::miplay::group::snapshot())
}

async fn health(State(app): State<Arc<AppState>>) -> Json<Value> {
    let count = app
        .configs
        .read()
        .map(|g| g.len())
        .unwrap_or(0);
    let last_pcm_secs_ago = app
        .bus
        .media_since()
        .map(|s| s.elapsed().as_secs());
    // P13 修复：有会话但没有任何输出任务活着 = 播放链路不健康；空闲时视为健康。
    let chain_healthy = app.bus.outputs_alive() > 0 || app.bus.sessions() == 0;
    Json(json!({
        "ok": chain_healthy,
        "version": crate::VERSION,
        "instances": count,
        "uptimeSeconds": app.started_at.elapsed().as_secs(),
        // 最近一帧 PCM 距今秒数；从未收到 PCM 时为 null
        "lastPcmSecondsAgo": last_pcm_secs_ago,
        "sessions": app.bus.sessions(),
        // P13 修复：输出侧真实健康（与入站 PCM / 控制会话严格区分）。
        "outputAlive": app.bus.outputs_alive(),
        "lastOutputSecondsAgo": app.bus.last_output().map(|s| s.elapsed().as_secs()),
    }))
}

/// `GET /api/artwork`：把手机推送的封面（已由 `artwork` 模块取回）直接给浏览器。
async fn artwork_image() -> Response {
    let Some(art) = crate::artwork::snapshot() else {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    };
    let mut response = Response::new(axum::body::Body::from(art.bytes));
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_str(&art.mime)
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("image/jpeg")),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("public, max-age=86400"),
    );
    if let Ok(etag) = axum::http::HeaderValue::from_str(&format!("\"v{}\"", art.version)) {
        headers.insert(axum::http::header::ETAG, etag);
    }
    response
}

/// `POST /api/artwork {"url": "…"}`：手动指定封面来源。
///
/// 手机 App 不带 `mCoverUrl` 时（实测小米音乐 `mCoverUrl`/`mArt` 都是空串），
/// 可用它补一张封面；也用于联调验证「取回 → WebUI 显示 → 转发接收端」整条链路。
async fn set_artwork(Json(body): Json<Value>) -> axum::response::Response {
    let url = body
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        // 空 URL 语义为「清除手动封面」，回到占位图 / 等手机真实数据。
        crate::artwork::clear();
        return Json(json!({"ok": true, "cleared": true})).into_response();
    }
    match crate::artwork::fetch_now(&url).await {
        Ok(size) => Json(json!({"ok": true, "url": url, "bytes": size})).into_response(),
        Err(e) => (axum::http::StatusCode::BAD_REQUEST, Json(json!({"ok": false, "url": url, "error": e}))).into_response(),
    }
}

async fn events_stream() -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let stream = stream::unfold(0u64, |tick| async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Some((
            Ok::<Event, Infallible>(Event::default().data(json!({"type": "refresh", "tick": tick + 1}).to_string())),
            tick + 1,
        ))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "json" | "map" => "application/json",
        _ => "application/octet-stream",
    }
}

async fn index(State(app): State<Arc<AppState>>) -> Response {
    let path = app.web_dir.join("index.html");
    match std::fs::read(&path) {
        Ok(bytes) => Html(String::from_utf8_lossy(&bytes).to_string()).into_response(),
        Err(_) => Html(
            "<!doctype html><html><body><h1>MiAirPlay</h1><p>WebUI 未构建：请先执行 \
             <code>cd webui &amp;&amp; npm run build</code></p></body></html>"
                .to_string(),
        )
        .into_response(),
    }
}

async fn asset(
    State(app): State<Arc<AppState>>,
    UrlPath(path): UrlPath<String>,
) -> Response {
    if path.contains("..") || path.contains('\\') {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    }
    let full = app.web_dir.join("assets").join(&path);
    match std::fs::read(&full) {
        Ok(bytes) => (
            [(axum::http::header::CONTENT_TYPE, content_type(&full))],
            bytes,
        )
            .into_response(),
        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

fn effective_settings(app: &AppState) -> Value {
    let configs = app
        .configs
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    let first = configs.first();
    json!({
        "speakerName": first.map(|c| c.name.clone()).unwrap_or_default(),
        "controlPort": first.map(|c| c.port).unwrap_or(0),
        "address": first.map(|c| c.address.clone()).unwrap_or_default(),
        "outputTarget": first.and_then(|c| c.ap2_target.clone()).unwrap_or_default(),
        "webPort": std::env::var("MIAIR_WEB_PORT").ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(18080),
        "captureEnabled": capture_enabled(),
        "instances": configs.iter().map(|c| json!({
            "name": c.name,
            "address": c.address,
            "port": c.port,
            "target": c.ap2_target.clone().unwrap_or_default(),
        })).collect::<Vec<_>>(),
        "saved": saved_settings(),
    })
}

async fn get_settings(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(effective_settings(&app))
}

/// 保存设置。返回 `restartRequired` 告知前端哪些字段需要重启容器才生效。
async fn put_settings(
    State(app): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let current = effective_settings(&app);
    let mut next = json!({});
    let mut restart_required = false;

    let take_string = |key: &str| -> Option<String> {
        body.get(key)
            .and_then(|v| v.as_str())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };

    if let Some(name) = take_string("speakerName") {
        restart_required |= current["speakerName"].as_str() != Some(name.as_str());
        next["speakerName"] = json!(name);
    }
    if let Some(target) = take_string("outputTarget") {
        restart_required |= current["outputTarget"].as_str() != Some(target.as_str());
        next["outputTarget"] = json!(target);
    }
    if let Some(port) = body.get("controlPort").and_then(|v| v.as_u64()) {
        restart_required |= current["controlPort"].as_u64() != Some(port);
        next["controlPort"] = json!(port);
    }
    if let Some(port) = body.get("webPort").and_then(|v| v.as_u64()) {
        restart_required |= current["webPort"].as_u64() != Some(port);
        next["webPort"] = json!(port);
    }
    if let Some(capture) = body.get("captureEnabled").and_then(|v| v.as_bool()) {
        set_capture_enabled(capture);
        next["captureEnabled"] = json!(capture);
    }

    let path = state::settings_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&path, serde_json::to_vec_pretty(&next).unwrap_or_default()) {
        log::warn!("设置保存失败 {}: {e}", path.display());
        return Json(json!({"ok": false, "error": e.to_string()}));
    }
    log::info!("设置已保存: {} {}", path.display(), next);
    emit(
        "info",
        "设置已保存",
        if restart_required { "部分字段需重启容器生效" } else { "已立即生效" },
    );
    Json(json!({"ok": true, "restartRequired": restart_required, "settings": next}))
}

// 可选 Bearer token 鉴权（S1-10）：设置 MIAIR_WEB_TOKEN 后，除 /api/health
// 与静态资源（/、/assets/*、favicon）外的所有 /api/* 请求需携带
// `Authorization: Bearer <token>`；未设置时行为不变（仅限局域网使用）。
fn web_token() -> Option<&'static str> {
    static TOKEN: OnceLock<Option<String>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            std::env::var("MIAIR_WEB_TOKEN")
                .ok()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
        })
        .as_deref()
}

async fn auth_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(expected) = web_token() else {
        return next.run(req).await;
    };
    let path_ok = req
        .uri()
        .path()
        .strip_prefix("/api/")
        .map(|rest| {
            // /api/health 保持免鉴权（供容器探活）
            rest != "health" && !rest.is_empty()
        })
        .unwrap_or(false);
    if !path_ok {
        return next.run(req).await;
    }
    let supplied = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim());
    if supplied == Some(expected) {
        next.run(req).await
    } else {
        axum::http::StatusCode::UNAUTHORIZED.into_response()
    }
}

pub async fn serve(app: Arc<AppState>, port: u16) -> Result<(), String> {
    let router = Router::new()
        .route("/api/dashboard", get(dashboard))
        .route("/api/health", get(health))
        // P13 多设备同步：组时间线观测（TIME_OFFSET 提交、成员截止时刻、同步误差）
        .route("/api/group", get(group_state))
        .route("/api/events", get(events_stream))
        .route("/api/artwork", get(artwork_image).post(set_artwork))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/devices", get(get_devices).put(put_devices))
        .route("/api/rediscover", post(rediscover))
        .route("/api/capture/stop", post(capture_stop))
        .route("/api/capture/start", post(capture_start))
        .route("/", get(index))
        .route("/assets/*path", get(asset))
        .fallback(get(index))
        .layer(axum::middleware::from_fn(auth_middleware))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| format!("WebUI 监听 {port} 失败: {e}"))?;
    log::info!("WebUI 已启动 → http://0.0.0.0:{port} (REST /api/dashboard, SSE /api/events)");
    axum::serve(listener, router)
        .await
        .map_err(|e| format!("WebUI 服务异常: {e}"))
}
