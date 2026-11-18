//! 实例生命周期管理：虚拟音箱的动态创建/销毁与期望态收敛。
//!
//! 把 main() 里原来的内联装配循环抽成 Manager：每个实例是一个自足单元
//! （Lyra/Lan5355/TcpReceiver 都带 stop()），Manager 按「虚拟 IP」登记句柄，
//! `apply_desired` 做差量收敛——停止多余、启动新增、配置变化（名/目标/端口）
//! 则先停后启（identity 重建，广播名随之更新）。
//!
//! 失败隔离：任一实例启动失败（如虚拟 IP 别名未就绪）只记日志/发活动事件，
//! 进入 30s 重试队列，绝不拖垮进程——与静态装配的 `?` 直接退出语义不同。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::task::JoinHandle;

use crate::discovery::lan5355::{self, Lan5355Responder};
use crate::identity::SpeakerIdentity;
use crate::lyra::server::LyraMptServer;
use crate::miplay::tcp::MiplayTcpReceiver;
use crate::web::{self, InstanceConfig};

pub struct Manager {
    instances: Mutex<HashMap<String, RunningInstance>>,
}

struct RunningInstance {
    config: InstanceConfig,
    lyra: LyraMptServer,
    lan: Lan5355Responder,
    handles: Vec<JoinHandle<()>>,
    /// S1-09：控制会话/WFD 子任务登记表，stop 时整树 abort。
    tasks: Option<Arc<crate::miplay::tcp::TaskRegistry>>,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

pub fn global() -> &'static Manager {
    MANAGER.get_or_init(Manager::new)
}

impl Manager {
    fn new() -> Self {
        Self { instances: Mutex::new(HashMap::new()) }
    }

    /// 当前运行中的实例配置快照（按虚拟 IP 排序，稳定输出）。
    pub fn snapshot_configs(&self) -> Vec<InstanceConfig> {
        let mut configs: Vec<InstanceConfig> = self
            .instances
            .lock()
            .map(|g| g.values().map(|r| r.config.clone()).collect())
            .unwrap_or_default();
        configs.sort_by(|a, b| a.address.cmp(&b.address));
        configs
    }

    /// 差量收敛到期望态。返回 (启动数, 停止数, 重启数)。
    pub async fn apply_desired(&self, desired: Vec<InstanceConfig>) -> (usize, usize, usize) {
        let (mut started, mut stopped, mut restarted) = (0usize, 0usize, 0usize);
        let desired_keys: Vec<String> =
            desired.iter().map(|c| c.address.clone()).collect();

        // 停止不在期望态里的实例
        let to_stop: Vec<String> = self
            .instances
            .lock()
            .map(|g| {
                g.keys()
                    .filter(|k| !desired_keys.contains(k))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for key in to_stop {
            self.stop_instance(&key).await;
            stopped += 1;
        }

        // 新增或配置变化的重启
        for config in desired {
            let key = config.address.clone();
            let current = self
                .instances
                .lock()
                .ok()
                .and_then(|g| g.get(&key).map(|r| r.config.clone()));
            match current {
                Some(existing) if existing.name == config.name
                    && existing.port == config.port
                    && existing.ap2_target == config.ap2_target =>
                {
                    continue; // 无变化
                }
                Some(_) => {
                    self.stop_instance(&key).await;
                    restarted += 1;
                }
                None => started += 1,
            }
            if let Err(e) = self.spawn_instance(config.clone()).await {
                log::warn!("实例 {} 启动失败（30s 后重试）: {e}", config.name);
                web::emit("error", "虚拟音箱启动失败", &format!("{}: {e}", config.name));
                if let Ok(mut g) = self.instances.lock() {
                    g.remove(&key);
                }
                RETRY.lock().ok().and_then(|mut g| {
                    if !g.iter().any(|c| c.address == config.address) {
                        g.push(config);
                    }
                    Some(())
                });
            }
        }
        // 期望集之外的地址从重试队列移除（已禁用/离线/删除的设备不再拉起）
        if let Ok(mut retry) = RETRY.lock() {
            retry.retain(|c| desired_keys.contains(&c.address));
            // 已在运行或本次成功启动的地址也不需要重试
            if let Ok(guard) = self.instances.lock() {
                retry.retain(|c| !guard.contains_key(&c.address));
            }
        }
        if started + stopped + restarted > 0 {
            log::info!(
                "实例收敛完成: 启动 {started} / 停止 {stopped} / 重启 {restarted}，当前 {} 个",
                self.snapshot_configs().len()
            );
        }
        sync_state_configs(self.snapshot_configs());
        (started, stopped, restarted)
    }

    pub async fn spawn_instance(&self, config: InstanceConfig) -> Result<(), String> {
        if self.instances.lock().map(|g| g.contains_key(&config.address)).unwrap_or(true) {
            return Err(format!("虚拟 IP {} 已被占用", config.address));
        }
        let last_octet: u8 = config
            .address
            .rsplit('.')
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("地址必须是 IPv4: {}", config.address))?;
        // 第 5 字节为身份代际（MIAIR_ID_GEN，默认 0）：手机妙播按 device_id 持久
        // 缓存显示名，缓存污染时升一代际即全员换新 ID，面板立即显示广播真名。
        let generation: u8 = std::env::var("MIAIR_ID_GEN")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mac = vec![0x02u8, 0x1D, 0xA9, 0x50, generation, last_octet];
        // S1-15：id_hash 不再每进程随机——从 /data/identity.json 复用或首次
        // 固化（旧设备零操作迁移；uuid 本身是 v5 确定性值）。
        let mut identity_struct = SpeakerIdentity::new(mac, &config.name, &config.address);
        identity_struct.id_hash = crate::identity::persistent_id_hash(
            &identity_struct.device_id(),
            &identity_struct.device_uuid(),
        );
        let identity = Arc::new(identity_struct);

        let mut lyra = LyraMptServer::start(identity.clone(), config.port)
            .await
            .map_err(|e| e.to_string())?;
        lyra.spawn();
        // S1-09 失败回滚：任一步启动失败，先回收已启动的部分再返回（重试
        // 队列下一轮重新拉起，避免半启动实例占着端口）。
        // 先把非 Send 的 Box<dyn StdError> 转成 String，避免它跨 await 存活。
        let lan_start =
            Lan5355Responder::start(identity.clone()).await.map_err(|e| e.to_string());
        let mut lan = match lan_start {
            Ok(l) => l,
            Err(msg) => {
                let _ = lyra.stop().await;
                return Err(msg);
            }
        };
        lan.spawn();
        let tcp_res = MiplayTcpReceiver::start(
            identity.clone(),
            config.port,
            config.ap2_target.clone(),
        )
        .await;
        let tcp = match tcp_res {
            Ok(t) => t,
            Err(_) => {
                let _ = lyra.stop().await;
                let _ = lan.stop().await;
                return Err("MiPlay TCP 启动失败".into());
            }
        };
        // S1-09：先取登记表再 spawn——spawn 后任一步失败都能整树回滚。
        let tcp_tasks = tcp.registry();
        let tcp_handle = tcp.spawn();
        let mut handles = vec![tcp_handle];
        // 目标名透传刷新循环（AP2/Classic 同样适用；缓存命中时开销为零）
        if let Some(spec) = config.ap2_target.clone() {
            let host = host_of(&spec);
            handles.push(tokio::spawn(async move {
                loop {
                    let resolved = crate::discovery::airplay_names::resolve(&host).await;
                    tokio::time::sleep(Duration::from_secs(if resolved.is_some() {
                        600
                    } else {
                        120
                    }))
                    .await;
                }
            }));
        }

        let target = config.ap2_target.as_deref().unwrap_or("未配置（仅 PCM 捕获）");
        log::info!(
            "虚拟音箱已上线: {} ({} @ {}:{}) → {}",
            config.name,
            identity.device_id(),
            config.address,
            config.port,
            target
        );
        web::emit(
            "info",
            "虚拟音箱已上线",
            &format!("{} @ {}:{} → {}", config.name, config.address, config.port, target),
        );
        self.instances.lock().map_err(|_| "实例表锁损坏")?.insert(
            config.address.clone(),
            RunningInstance { config, lyra, lan, handles, tasks: Some(tcp_tasks) },
        );
        Ok(())
    }

    pub async fn stop_instance(&self, key: &str) {
        let removed = self
            .instances
            .lock()
            .ok()
            .and_then(|mut g| g.remove(key));
        let Some(mut running) = removed else { return };
        let _ = running.lyra.stop().await;
        let _ = running.lan.stop().await;
        for handle in &running.handles {
            handle.abort();
        }
        // S1-09：控制会话/WFD 任务树整树 abort（abort 接收循环不会波及
        // 已 spawn 的连接/媒体任务，必须显式收敛）。
        if let Some(tasks) = running.tasks.take() {
            tasks.abort_all();
        }
        lan5355::unregister_announcer(key);
        log::info!("虚拟音箱已下线: {} @ {}", running.config.name, key);
        web::emit("info", "虚拟音箱已下线", &format!("{} @ {}", running.config.name, key));
    }

    /// 启动失败实例的 30s 重试循环（进程级一次）。
    pub fn spawn_retry_loop(&'static self) {
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let pending: Vec<InstanceConfig> = RETRY
                    .lock()
                    .map(|mut g| std::mem::take(&mut *g))
                    .unwrap_or_default();
                for config in pending {
                    if let Err(e) = self.spawn_instance(config.clone()).await {
                        log::debug!("实例 {} 重试仍失败: {e}", config.name);
                        RETRY.lock().ok().and_then(|mut g| {
                            g.push(config);
                            Some(())
                        });
                    }
                }
            }
        });
    }
}

static RETRY: Mutex<Vec<InstanceConfig>> = Mutex::new(Vec::new());

/// 把运行态快照同步进 AppState（WebUI dashboard/设置页读取）。
fn sync_state_configs(configs: Vec<InstanceConfig>) {
    if let Some(app) = web::state() {
        if let Ok(mut guard) = app.configs.write() {
            *guard = configs;
        }
    }
}

/// 目标串里剥出 host（去掉 classic:// / ap2:// / auto:// 前缀与端口）。
/// S2-11：补 auto:// 剥离（自动模式保存的目标串可能带该前缀）。
fn host_of(spec: &str) -> String {
    let stripped = spec
        .trim_start_matches("classic://")
        .trim_start_matches("ap2://")
        .trim_start_matches("auto://");
    stripped
        .rsplit_once(':')
        .map(|(h, _)| h.to_string())
        .unwrap_or_else(|| stripped.to_string())
}

#[cfg(test)]
mod tests {
    use super::host_of;

    // S2-11：四态前缀覆盖（auto / ap2 / classic / 无前缀）。
    #[test]
    fn host_of_strips_all_prefixes() {
        assert_eq!(host_of("auto://192.168.1.5:7000"), "192.168.1.5");
        assert_eq!(host_of("ap2://192.168.1.5:7000"), "192.168.1.5");
        assert_eq!(host_of("classic://192.168.1.5:7000"), "192.168.1.5");
        assert_eq!(host_of("192.168.1.5:7000"), "192.168.1.5");
        // 无端口：整串即 host
        assert_eq!(host_of("auto://speaker.local"), "speaker.local");
    }
}
