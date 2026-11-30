//! 实例生命周期管理（supervisor 角色，P10 §6.3）：虚拟音箱的动态创建/销毁
//! 与期望态收敛。
//!
//! 把 main() 里原来的内联装配循环抽成 Manager：每个实例是一个自足单元
//! （Lyra/Lan5355/TcpReceiver 都带 stop()），Manager 按「虚拟 IP」登记句柄，
//! `apply_desired` 做差量收敛——停止多余、启动新增、配置变化（名/目标/端口）
//! 则先停后启（identity 重建，广播名随之更新）。
//!
//! 失败隔离：任一实例启动失败（如虚拟 IP 别名未就绪）只记日志/发活动事件，
//! 进入 30s 重试队列，绝不拖垮进程——与静态装配的 `?` 直接退出语义不同。
//!
//! P10：每个运行实例的取消任务集合（cancel 任务集合 + joins）收进
//! `InstanceCtx`——沿用 P8 已有的 `TaskRegistry`（AbortHandle）模式包装，
//! 不引入新依赖。stop 时由 ctx 整树收敛。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::task::JoinHandle;

use crate::discovery::lan5355::{self, Lan5355Responder};
use crate::identity::SpeakerIdentity;
use crate::lyra::server::LyraMptServer;
use crate::miplay::tcp::MiplayTcpReceiver;
use crate::web::{self, InstanceConfig};

/// P13 多设备同步：同一台手机可同时投送的虚拟音箱上限。
///
/// 协议 `docs/04-miplay-protocol.md` §8.1 的 `MaximumParticipantCount=63`：
/// 手机端组内成员数有硬上限，超过后组加入会被静默忽略，因此这里提前拒绝，
/// 避免出现「配置了第 64 台但永远收不到投送」的假象。
pub const MAX_INSTANCES: usize = 63;

/// 单个运行实例的取消/回收上下文（P10 §6.3：InstanceCtx supervisor 角色）。
///
/// - `tasks`：S1-09 的控制会话/WFD 子任务登记表（TaskRegistry/AbortHandle），
///   stop 时整树 abort（abort 接收循环不会波及已 spawn 的连接/媒体任务，
///   必须显式收敛）。
/// - `joins`：实例自身的后台循环任务（目标名透传刷新等）句柄集合，stop 时
///   全部 abort 并清空。
pub struct InstanceCtx {
    /// 当前实例配置（启动时的快照）。
    pub config: InstanceConfig,
    /// cancel 任务集合：控制会话/WFD 任务树（abort-all 语义，幂等）。
    tasks: Option<Arc<crate::miplay::tcp::TaskRegistry>>,
    /// joins：实例自有后台任务的 JoinHandle 集合。
    joins: Mutex<Vec<JoinHandle<()>>>,
}

impl InstanceCtx {
    pub fn new(config: InstanceConfig) -> Self {
        Self {
            config,
            tasks: None,
            joins: Mutex::new(Vec::new()),
        }
    }

    /// 登记控制会话/WFD 任务树（由 MiplayTcpReceiver 的 registry 提供）。
    pub fn set_task_registry(&mut self, tasks: Arc<crate::miplay::tcp::TaskRegistry>) {
        self.tasks = Some(tasks);
    }

    /// 登记一个实例自有后台任务：同时进 TaskRegistry 与 joins。
    pub fn track(&self, handle: JoinHandle<()>) {
        if let Some(tasks) = &self.tasks {
            tasks.register(&handle);
        }
        if let Ok(mut joins) = self.joins.lock() {
            joins.retain(|h| !h.is_finished());
            joins.push(handle);
        }
    }

    /// 取消全部登记任务（幂等）：先 abort joins，再整树 abort 任务树。
    pub fn cancel(&mut self) {
        if let Ok(mut joins) = self.joins.lock() {
            for handle in joins.drain(..) {
                handle.abort();
            }
        }
        // S1-09：控制会话/WFD 任务树整树 abort（abort 接收循环不会波及
        // 已 spawn 的连接/媒体任务，必须显式收敛）。
        if let Some(tasks) = self.tasks.take() {
            tasks.abort_all();
        }
    }
}

pub struct Manager {
    instances: Mutex<HashMap<String, RunningInstance>>,
}

struct RunningInstance {
    config: InstanceConfig,
    lyra: LyraMptServer,
    lan: Lan5355Responder,
    /// P13 DACP 远程控制服务端（接收端面板 Play/Pause 按钮 → 本地输出）。
    dacp: crate::dacp::DacpServer,
    /// P10：取消任务集合 + joins（见 `InstanceCtx`）。
    ctx: InstanceCtx,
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
        // P13：组内成员数硬上限（协议 §8.1 MaximumParticipantCount=63）。
        let running = self.instances.lock().map(|g| g.len()).unwrap_or(0);
        if running >= MAX_INSTANCES {
            return Err(format!(
                "实例数已达上限 {MAX_INSTANCES}（协议 §8.1 MaximumParticipantCount），无法启动 {}",
                config.address
            ));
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

        // 傻瓜化部署（用户要求 m07527：部署零手工步骤）：虚拟 IP 别名由程序
        // 在启动实例前自动挂到默认出口网卡上（此前要求手工 `ip addr add
        // .../24 dev br-lan label br-lan:v1x`，漏掉就 "Cannot assign
        // requested address" 起不来）。需要 NET_ADMIN capability。
        if let Err(e) = ensure_virtual_alias(&config.address) {
            log::warn!(
                "虚拟 IP {} 别名挂载失败（将继续尝试绑定，宿主可能已手工配置）: {e}",
                config.address
            );
        }

        // P10：实例级取消上下文（TaskRegistry + joins）随实例一起创建。
        let mut ctx = InstanceCtx::new(config.clone());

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
        // P13 DACP：接收端（Shairport4w 等）面板 Play/Pause 按钮通过
        // _dacp._tcp + /ctrl-int/1/<cmd> 控制播放。端口 = 实例控制端口 + 600
        // （8899/8900/8901 → 9499/9500/9501，彼此不冲突）；ID 由 device_id 派生。
        let dacp_port = config.port.saturating_add(600);
        let dacp = match crate::dacp::DacpServer::start(identity.clone(), dacp_port).await {
            Ok(d) => d,
            Err(msg) => {
                let _ = lyra.stop().await;
                let _ = lan.stop().await;
                return Err(msg);
            }
        };
        // mDNS `_dacp._tcp` 通告与查询响应由 lyra 的 5353 收发循环统一承担
        // （复用同一 socket，避免 SO_REUSEPORT 抢包）。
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
                let mut dacp = dacp;
                dacp.stop().await;
                return Err("MiPlay TCP 启动失败".into());
            }
        };
        // S1-09：先取登记表再 spawn——spawn 后任一步失败都能整树回滚。
        let tcp_tasks = tcp.registry();
        ctx.set_task_registry(tcp_tasks);
        let tcp_handle = tcp.spawn();
        ctx.track(tcp_handle);
        // 目标名透传刷新循环（AP2/Classic 同样适用；缓存命中时开销为零）
        if let Some(spec) = config.ap2_target.clone() {
            let host = host_of(&spec);
            let refresh = tokio::spawn(async move {
                loop {
                    let resolved = crate::discovery::airplay_names::resolve(&host).await;
                    tokio::time::sleep(Duration::from_secs(if resolved.is_some() {
                        600
                    } else {
                        120
                    }))
                    .await;
                }
            });
            ctx.track(refresh);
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
            RunningInstance { config, lyra, lan, dacp, ctx },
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
        running.dacp.stop().await;
        // P10：ctx.cancel() = joins abort + 任务树整树 abort（幂等）。
        running.ctx.cancel();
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
        .trim_start_matches("ap2std://")
        .trim_start_matches("auto://");
    stripped
        .rsplit_once(':')
        .map(|(h, _)| h.to_string())
        .unwrap_or_else(|| stripped.to_string())
}

/// 在默认路由网卡上挂 `addr/32` 别名（幂等：已存在则跳过）。
///
/// 自动桥接模式的部署前提：容器需 `--cap-add NET_ADMIN`（host 网络下才能
/// 操作宿主网卡）。失败只告警不阻断——宿主可能已手工配置好别名。
fn ensure_virtual_alias(addr: &str) -> Result<(), String> {
    // 已存在则跳过（`ip addr show dev <if> <addr>` 返回 0 即已挂载）
    let dev = default_iface()?;
    let check = std::process::Command::new("ip")
        .args(["addr", "show", "dev", &dev])
        .output()
        .map_err(|e| format!("执行 ip 命令失败: {e}"))?;
    if check.status.success() && String::from_utf8_lossy(&check.stdout).contains(addr) {
        return Ok(());
    }
    let out = std::process::Command::new("ip")
        .args(["addr", "add", &format!("{addr}/32"), "dev", &dev])
        .output()
        .map_err(|e| format!("执行 ip 命令失败: {e}"))?;
    if out.status.success() {
        log::info!("虚拟 IP 别名已自动挂载: {addr}/32 dev {dev}");
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// 读默认路由的出口网卡（`ip route show default` 首行 `dev <name>`）。
fn default_iface() -> Result<String, String> {
    let out = std::process::Command::new("ip")
        .args(["route", "show", "default"])
        .output()
        .map_err(|e| format!("执行 ip 命令失败: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let dev = text
        .split_whitespace()
        .zip(text.split_whitespace().skip(1))
        .find(|(k, _)| *k == "dev")
        .map(|(_, v)| v.to_string())
        .ok_or_else(|| format!("无法从默认路由解析网卡: {text}"))?;
    Ok(dev)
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
