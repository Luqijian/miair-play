//! AppState（P10 §6.3）：只读聚合 + EventBus。
//!
//! - `configs`：运行中实例的镜像（由 instance::Manager 在收敛后写入；
//!   静态模式 = 启动集）——这是 AppState 唯一可写聚合项。
//! - `bus: EventBus`：事件/日志环形缓冲 + sessions/pcm 活动信号。
//! - `media_info`：手机推送的歌曲元数据快照（会话结束时丢弃）。
//!
//! 路由（mod.rs）只做读聚合与控制下发；外部模块（media.rs / control.rs /
//! tcp.rs 等）通过本模块的公共函数写入，名字与签名保持不变。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::events::EventBus;

/// 会话闪断后元数据的保留时长。
///
/// 真机实测（2026-11-30 手机 f812332b → LQJ-WORKSTATION）：手机侧断流后
/// `MiPlay WFD 会话结束` → 约 31s 才重新 `OpenDevice` 恢复投送。若宽限期
/// 短于这个间隔，WebUI 时间线会在重连前先被清成「暂无投送」、重连后再
/// 跳回来，正是用户反馈的「时间线消失又出现」。取 45s 覆盖实测 31s 并
/// 留 14s 余量；真正的长时间停止投送仍会在 45s 后归零。
pub(crate) const MEDIA_GRACE: Duration = Duration::from_secs(45);

#[derive(Clone, Debug)]
pub struct InstanceConfig {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub ap2_target: Option<String>,
}

/// 手机 `SetMediaInfo(0x0012)` 推送的歌曲元数据。
///
/// 这是**条件性协议能力**：不同 App/系统版本不一定带全部字段，也可能完全不带。
/// 缺失时 WebUI 回落到「妙播实时投送」占位文案，不显示上一首的旧值。
#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub source_name: String,
    pub cover_url: String,
    pub duration_secs: u64,
    pub position_secs: u64,
    pub updated: Option<Instant>,
}

impl MediaInfo {
    /// 至少要有标题/歌手/专辑之一才算有效，避免空载荷覆盖掉已有信息。
    pub fn is_meaningful(&self) -> bool {
        !self.title.is_empty() || !self.artist.is_empty() || !self.album.is_empty()
    }
}

pub struct AppState {
    /// 运行中实例的镜像（由 instance::Manager 在收敛后写入；静态模式 = 启动集）。
    pub configs: std::sync::RwLock<Vec<InstanceConfig>>,
    pub web_dir: PathBuf,
    pub started_at: Instant,
    pub(crate) bus: EventBus,
    pub(crate) media_info: Mutex<Option<MediaInfo>>,
    /// 手机最近一次 SetVolume 上报的音量（0–100）；`VOLUME_UNSET` = 会话尚未上报，
    /// WebUI 显示 "—" 而非假数据。会话断开不清零——重连后手机会重新上报。
    pub(crate) volume_pct: std::sync::atomic::AtomicU32,
    /// P13 修复（手机 MiPlay 会话闪断）：会话结束后元数据的宽限截止时刻。
    /// 手机偶发 TEARDOWN→数秒级到数十秒级重连（真机观测最长 31s），若会话
    /// 一结束就立刻清空元数据，WebUI 时间线会「消失又出现」。改为延迟
    /// [`MEDIA_GRACE`] 再清：宽限期内重连则元数据无缝保留。
    pub(crate) media_grace: Mutex<Option<Instant>>,
}

static STATE: OnceLock<Arc<AppState>> = OnceLock::new();

pub fn state() -> Option<&'static Arc<AppState>> {
    STATE.get()
}

pub fn init(configs: Vec<InstanceConfig>, web_dir: PathBuf) -> Arc<AppState> {
    let app = Arc::new(AppState {
        configs: std::sync::RwLock::new(configs),
        web_dir,
        started_at: Instant::now(),
        bus: EventBus::new(),
        media_info: Mutex::new(None),
        volume_pct: std::sync::atomic::AtomicU32::new(VOLUME_UNSET),
        media_grace: Mutex::new(None),
    });
    let _ = STATE.set(app.clone());
    app
}

pub(crate) fn mmss(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

pub fn emit(level: &str, title: &str, detail: &str) {
    if let Some(app) = state() {
        app.bus.emit(level, title, detail);
    }
}

pub fn push_log(level: &str, module: &str, message: &str) {
    if let Some(app) = state() {
        app.bus.push_log(level, module, message);
    }
}

pub fn set_session(active: bool) {
    if let Some(app) = state() {
        if active {
            app.bus.session_up();
            // 重连即取消宽限（元数据继续沿用）。
            if let Ok(mut guard) = app.media_grace.lock() {
                *guard = None;
            }
        } else {
            app.bus.session_down();
            // P13 兜底：控制会话归零时强制清零输出存活信号。
            // 输出任务卡在 paused/teardown 时 OutputGuard 不会 Drop，
            // 若不强制清零会导致 outputAlive 永久残留、WebUI 假健康。
            if app.bus.sessions() == 0 {
                app.bus.reset_outputs();
            }
            // P13 修复（时间线闪断）：不立刻丢弃元数据，进入宽限期。
            // 手机偶发 TEARDOWN→数十秒级重连，立刻清空会让 WebUI 时间线
            // 「消失又出现」；宽限期内重连则无缝保留，真停止则到期清除。
            if app.bus.sessions() == 0 {
                if let Ok(mut guard) = app.media_grace.lock() {
                    if guard.is_none() {
                        *guard = Some(Instant::now() + MEDIA_GRACE);
                    }
                }
            }
        }
    }
}

/// 宽限期到期后真正清空元数据（dashboard 聚合前调用）。
pub fn expire_stale_media() {
    if let Some(app) = state() {
        let due = app
            .media_grace
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|t| Instant::now() >= t)
            .unwrap_or(false);
        if due && app.bus.sessions() == 0 {
            if let Ok(mut guard) = app.media_info.lock() {
                *guard = None;
            }
            crate::artwork::clear();
            if let Ok(mut guard) = app.media_grace.lock() {
                *guard = None;
            }
        }
    }
}

/// 元数据是否处于会话闪断宽限期内（dashboard 的 playing 用它避免闪烁）。
pub fn media_grace_active() -> bool {
    state()
        .and_then(|app| app.media_grace.lock().ok().and_then(|g| *g))
        .map(|t| Instant::now() < t)
        .unwrap_or(false)
}

/// 输出任务健康信号（P13 修复）：与入站控制通道 `set_session` 严格区分。
/// 由各输出任务在建立成功时置 true、收尾时置 false；WebUI 据此区分
/// "手机连着"与"真的在往接收端推流"。
pub fn set_output_active(active: bool) {
    if let Some(app) = state() {
        if active {
            app.bus.output_up();
        } else {
            app.bus.output_down();
        }
    }
}

/// 每次成功向接收端推送一帧都刷新（严格区分入站 PCM 的 note_pcm_activity）。
pub fn note_output_activity() {
    if let Some(app) = state() {
        app.bus.note_output();
    }
}

/// 输出任务生命周期守卫：构造即标记活着，Drop 必然标记收尾，
/// 覆盖 `break` / `return Err` / panic 之外的所有正常退出路径。
pub struct OutputGuard;
impl OutputGuard {
    pub fn new() -> Self {
        set_output_active(true);
        Self
    }
}
impl Default for OutputGuard {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for OutputGuard {
    fn drop(&mut self) {
        set_output_active(false);
    }
}

/// 记录手机推送的歌曲元数据（由 `control.rs::set_media_info` 调用）。
pub fn set_media_info(info: MediaInfo) {
    // 先拼好事件文案，再移动 info 进状态锁。
    let detail = format!(
        "{} · {}",
        if info.title.is_empty() { "未知曲目" } else { info.title.as_str() },
        if info.artist.is_empty() { "未知歌手" } else { info.artist.as_str() },
    );
    if let Some(app) = state() {
        if let Ok(mut guard) = app.media_info.lock() {
            *guard = Some(info);
        }
        // 新元数据到达即取消宽限。
        if let Ok(mut guard) = app.media_grace.lock() {
            *guard = None;
        }
        emit("info", "歌曲元数据已更新", &detail);
    }
}

/// 重锚当前播放位置（手机 SetPosition 到达时调用；此后进度从该位置走墙钟）。
pub fn set_media_position(secs: u64) {
    if let Some(app) = state() {
        if let Ok(mut guard) = app.media_info.lock() {
            if let Some(info) = guard.as_mut() {
                info.position_secs = secs;
                info.updated = Some(Instant::now());
            }
        }
    }
}

/// 手机 SetVolume 上报的音量水位标记：`VOLUME_UNSET` = 本会话尚未上报。
pub(crate) const VOLUME_UNSET: u32 = u32::MAX;

/// 记录手机音量（`control.rs::set_volume` 调用），供 WebUI 显示真实值。
pub fn set_volume_percent(pct: u32) {
    if let Some(app) = state() {
        app.volume_pct
            .store(pct.min(100), std::sync::atomic::Ordering::Relaxed);
    }
}

/// 当前音量；会话从未上报过则返回 None（前端显示 "—"）。
pub fn volume_percent() -> Option<u32> {
    let v = state()
        .map(|app| app.volume_pct.load(std::sync::atomic::Ordering::Relaxed))
        .unwrap_or(VOLUME_UNSET);
    (v != VOLUME_UNSET).then_some(v)
}

/// 读取当前歌单元数据快照（无则返回 None）。
pub fn media_info() -> Option<MediaInfo> {
    state().and_then(|app| app.media_info.lock().ok().and_then(|g| g.clone()))
}

pub fn report_peak(peak: i32) {
    if let Some(app) = state() {
        app.bus.report_peak(peak);
    }
}

/// 每次 PCM 块到达都刷新（media.rs 媒体循环调用），供 /api/health 的
/// lastPcmSecondsAgo 反映「最近一次 PCM 活动」而不是「会话开始时间」。
pub fn note_pcm_activity() {
    if let Some(app) = state() {
        app.bus.note_activity();
    }
}

/// WAV 捕获开关（WebUI「停止捕获」）。关闭后音频转发照常，只是不再落盘。
static CAPTURE_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

pub fn capture_enabled() -> bool {
    CAPTURE_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_capture_enabled(enabled: bool) {
    CAPTURE_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// Settings（WebUI 设置页持久化）
//
// 落盘 `/data/settings.json`：名称 / 控制端口 / 输出目标 / WebUI 端口需要重启
// 生效（由 main.rs 启动时读取覆盖默认值）；WAV 捕获开关立即生效。
// ---------------------------------------------------------------------------

pub(crate) fn settings_path() -> PathBuf {
    std::env::var("MIAIR_SETTINGS")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/settings.json"))
}

/// 读取已保存的设置（无文件/损坏时返回空对象，不阻塞启动）。
pub fn saved_settings() -> Value {
    let path = settings_path();
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    }
}

/// 读取保存值中的字符串（供 main.rs 覆盖默认值）。
pub fn saved_string(key: &str) -> Option<String> {
    saved_settings()
        .get(key)
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 读取保存值中的整数。
pub fn saved_u16(key: &str) -> Option<u16> {
    let raw = saved_settings().get(key).cloned()?;
    raw.as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| raw.as_str().and_then(|v| v.parse().ok()))
}

/// 包裹 env_logger：每条日志同时进入 WebUI 的环形缓冲。
pub struct WebLogger<T: log::Log>(pub T);

impl<T: log::Log> log::Log for WebLogger<T> {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.0.enabled(metadata)
    }
    fn log(&self, record: &log::Record<'_>) {
        push_log(&record.level().to_string(), record.target(), &format!("{}", record.args()));
        self.0.log(record);
    }
    fn flush(&self) {
        self.0.flush();
    }
}
