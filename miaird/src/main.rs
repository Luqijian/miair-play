//! MiAirPlay 桥接守护进程入口（P5 + 自动桥接）。
//!
//! 两种运行模式：
//! - **静态模式**：CLI `--instance NAME@ADDRESS[@TARGET]`（可重复）或环境变量
//!   `MIAIR_INSTANCES`；显式指定即完全按配置装配。
//! - **自动模式**（默认）：桥接列表 = 本轮 mDNS 发现结果的镜像——
//!   每台发现的 AirPlay 设备一个虚拟音箱实例，名字透传发现的设备名；
//!   用户只能在 WebUI 改启用/协议版本/重命名（偏好存 `/data/devices.json`），
//!   设备从扫描结果消失即停止桥接（不保留）。
//! CLI 为手写解析（clap_lex 依赖 edition2024，服务器 rust 1.83 不支持）。

use std::path::PathBuf;
use std::sync::Arc;

use miaird::web::{self, WebLogger};

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

fn parse_instance_spec(spec: &str, port: u16) -> Option<web::InstanceConfig> {
    let parts: Vec<&str> = spec.split('@').collect();
    if parts.len() < 2 || parts[0].is_empty() || parts[1].is_empty() {
        return None;
    }
    Some(web::InstanceConfig {
        name: parts[0].trim().to_string(),
        address: parts[1].trim().to_string(),
        port,
        ap2_target: parts
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
    })
}

struct Options {
    /// CLI/env 静态实例（可能为空 = 纯自动模式）
    static_instances: Vec<web::InstanceConfig>,
    web_port: u16,
    web_dir: PathBuf,
    log_level: String,
}

fn parse_args() -> Result<Options, String> {
    // 优先级：CLI > 环境变量 > /data/settings.json（WebUI 设置页保存值）> 默认值。
    let mut name = env("MIAIR_NAME")
        .or_else(|| web::saved_string("speakerName"))
        .unwrap_or_else(|| "MiAirPlay-Rust".into());
    let mut address = env("MIAIR_ADDRESS").unwrap_or_else(|| "192.168.50.252".into());
    let mut port: u16 = env("MIAIR_PORT")
        .and_then(|v| v.parse().ok())
        .or_else(|| web::saved_u16("controlPort"))
        .unwrap_or(8899);
    let mut ap2_target = env("MIAIR_AP2_TARGET");
    let mut web_port: u16 = env("MIAIR_WEB_PORT")
        .and_then(|v| v.parse().ok())
        .or_else(|| web::saved_u16("webPort"))
        .unwrap_or(8080);
    let mut web_dir = env("MIAIR_WEB_DIR").unwrap_or_else(|| "/usr/local/share/miair/webui".into());
    let log_level = env("RUST_LOG").unwrap_or_else(|| "info".into());
    let mut cli_instances: Vec<web::InstanceConfig> = Vec::new();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let value = |i: usize| -> Result<String, String> {
            args.get(i + 1)
                .cloned()
                .ok_or_else(|| format!("{flag} 缺少参数值"))
        };
        match flag {
            "--name" => name = value(i)?,
            "--address" => address = value(i)?,
            "--port" => port = value(i)?.parse().map_err(|_| "--port 必须是整数".to_string())?,
            "--ap2-target" => ap2_target = Some(value(i)?),
            "--web-port" => {
                web_port = value(i)?.parse().map_err(|_| "--web-port 必须是整数".to_string())?
            }
            "--web-dir" => web_dir = value(i)?,
            "--log-level" => {}
            "--instance" => {
                let spec = value(i)?;
                let instance = parse_instance_spec(&spec, port)
                    .ok_or_else(|| format!("--instance 格式应为 NAME@ADDRESS[@AP2_TARGET]: {spec}"))?;
                cli_instances.push(instance);
            }
            "--help" | "-h" => {
                println!(
                    "用法: miaird [选项]\n  --instance NAME@IP[@AP2_TARGET]  静态多实例（可重复）\n  \
                     --name/--address/--port/--ap2-target         单实例\n  \
                     --web-port/--web-dir/--log-level             WebUI\n\
                     环境变量: MIAIR_INSTANCES（分号分隔，静态模式）, MIAIR_NAME, MIAIR_ADDRESS, \
                     MIAIR_AP2_TARGET, MIAIR_WEB_PORT, MIAIR_IP_BASE, MIAIR_IP_COUNT, RUST_LOG\n\
                     默认（未给 --instance/MIAIR_INSTANCES）为自动模式：按局域网发现 + \
                     /data/devices.json 的设备偏好自动桥接"
                );
                std::process::exit(0);
            }
            other => return Err(format!("未知参数: {other}")),
        }
        i += if matches!(flag, "--help" | "-h") { 1 } else { 2 };
    }

    let mut static_instances = cli_instances;
    if static_instances.is_empty() {
        if let Some(specs) = env("MIAIR_INSTANCES") {
            for spec in specs.split(';').filter(|s| !s.trim().is_empty()) {
                let instance = parse_instance_spec(spec.trim(), port)
                    .ok_or_else(|| format!("MIAIR_INSTANCES 项格式错误: {spec}"))?;
                static_instances.push(instance);
            }
        }
    }
    if static_instances.is_empty() {
        // 兼容 P1/P2 单实例 env：仅在显式给出名称/地址时启用，避免 settings.json
        // 里的遗留 outputTarget 把自动模式拉回静态模式（自动模式替代该回退）。
        if env("MIAIR_NAME").is_some() || env("MIAIR_ADDRESS").is_some() {
            static_instances.push(web::InstanceConfig {
                name,
                address,
                port,
                ap2_target: ap2_target.or_else(|| web::saved_string("outputTarget")),
            });
        }
    }
    Ok(Options { static_instances, web_port, web_dir: PathBuf::from(web_dir), log_level })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = parse_args()?;
    // 供 WebUI 设置页显示实际生效值（env 未显式设置时用解析结果补齐）。
    if std::env::var("MIAIR_WEB_PORT").is_err() {
        std::env::set_var("MIAIR_WEB_PORT", options.web_port.to_string());
    }
    // S1-15：身份持久化目录（默认 /data，与 devices.json/settings.json 一致）。
    // identity.json 记录 device_id/uuid/id_hash，跨进程固定 idHash。
    miaird::identity::set_data_dir(std::path::PathBuf::from(
        std::env::var("MIAIR_DATA_DIR").unwrap_or_else(|_| "/data".into()),
    ));

    let manager = miaird::instance::global();

    // 静态模式：显式给出实例（CLI/env）；自动模式：发现结果即桥接列表。
    let mut initial = options.static_instances.clone();
    let auto_mode = initial.is_empty();
    if auto_mode {
        // 先跑一轮发现再装配：冷启动不依赖「缓存 target」，避免空列表启动。
        miaird::discovery::airplay_browse::refresh_once().await;
        let (desired, views, warnings) = miaird::devices::recalc(control_port_value());
        for warning in &warnings {
            log::info!("{warning}");
        }
        log::info!(
            "自动桥接模式: 发现 {} 台设备，初始 {} 个实例",
            views.len(),
            desired.len()
        );
        initial = desired;
    }

    // WebUI 状态必须先初始化，日志采集器才能把容器日志写进诊断页。
    let app = web::init(initial.clone(), options.web_dir.clone());
    let base = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(&options.log_level),
    )
    .format_timestamp_millis()
    .build();
    log::set_max_level(base.filter());
    log::set_boxed_logger(Box::new(WebLogger(base)))
        .map_err(|e| format!("初始化日志失败: {e}"))?;

    for config in &initial {
        if let Err(e) = manager.spawn_instance(config.clone()).await {
            log::warn!("实例 {} 启动失败（30s 后重试）: {e}", config.name);
        }
    }
    manager.spawn_retry_loop();

    if auto_mode {
        // 发现服务负责刷新（定时 + mDNS 事件触发），每轮结束 notify；
        // 调度循环收到通知即按最新发现 + 偏好重算并差量收敛。
        let control_port = control_port_value();
        miaird::discovery::airplay_browse::spawn(60);
        let wake = miaird::discovery::airplay_browse::notify();
        tokio::spawn(async move {
            let mut last_views: Vec<String> = Vec::new();
            loop {
                wake.notified().await;
                let (desired, views, warnings) = miaird::devices::recalc(control_port);
                for warning in &warnings {
                    log::info!("{warning}");
                }
                // 设备集合变化时记一条活动事件（上线/下线一目了然）
                let keys: Vec<String> = views.iter().map(|v| v.key.clone()).collect();
                if keys != last_views {
                    let added: Vec<&String> =
                        keys.iter().filter(|k| !last_views.contains(k)).collect();
                    let removed: Vec<&String> =
                        last_views.iter().filter(|k| !keys.contains(k)).collect();
                    for key in &added {
                        if let Some(view) = views.iter().find(|v| &v.key == *key) {
                            web::emit(
                                "info",
                                "发现 AirPlay 设备",
                                &format!(
                                    "{} @ {}:{}（{}）",
                                    view.name, view.ip, view.port, view.mode
                                ),
                            );
                        }
                    }
                    for key in &removed {
                        web::emit("info", "设备离开局域网", key);
                    }
                    last_views = keys;
                }
                manager.apply_desired(desired).await;
            }
        });
    }

    let web_app = app.clone();
    tokio::spawn(async move {
        if let Err(e) = web::serve(web_app, options.web_port).await {
            log::warn!("WebUI 服务结束: {e}");
        }
    });

    log::info!(
        "MiAirPlay {} 就绪: {} 个实例，{}，WebUI 端口 {}",
        miaird::VERSION,
        initial.len(),
        if auto_mode { "自动桥接模式" } else { "静态模式" },
        options.web_port
    );
    // S2-13：SIGTERM（容器 stop 的默认信号）与 ctrl_c 等价处理——先记日志，
    // 再收敛所有实例（stop_instance 会 abort Lyra/5355/TCP/WFD 任务树）后退出。
    // Windows 无 SIGTERM：行为保持原样（仅 ctrl_c）。
    #[cfg(unix)]
    {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    log::info!("收到退出信号，停止全部实例");
    for config in manager.snapshot_configs() {
        manager.stop_instance(&config.address).await;
    }
    Ok(())
}

fn control_port_value() -> u16 {
    env("MIAIR_PORT")
        .and_then(|v| v.parse().ok())
        .or_else(|| web::saved_u16("controlPort"))
        .unwrap_or(8899)
}
