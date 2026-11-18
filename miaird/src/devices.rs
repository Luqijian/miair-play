//! 设备偏好：桥接列表 = 发现结果的镜像，用户只维护每台设备的偏好。
//!
//! 与旧 `mapping.rs` 的区别（2026-11-18 重构）：
//! - **不再手工建表**：所有桥接目标由本轮 mDNS 发现推导，一台物理设备一条；
//!   发现不到的设备立即不桥接（用户选择「立即移除」）。
//! - 用户只能改三项：`enabled` / `mode`（协议版本）/ `name`（重命名，
//!   默认空 = 透传发现的设备名）。
//! - 没有删除、没有手动添加、没有 dismissed 黑名单。
//! - `virtual_ip` 按设备记忆并复用：虚拟 IP 决定 device_id，复用可保证手机端
//!   面板身份与名字缓存稳定。
//!
//! 设备身份 `instance_key` 由发现层给出（剥离后的实例名@IP）：同 IP 的
//! `_raop`/`_airplay` 双记录归为一台，同名但不同 IP 的两台设备互不干扰。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::discovery::airplay_browse::SeenSpeaker;
use crate::web::InstanceConfig;

fn default_true() -> bool {
    true
}

fn default_mode() -> String {
    "auto".into()
}

/// 单台设备的用户偏好（按 `instance_key` 持久化）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevicePrefs {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// `auto`（默认，用发现层 ap2 优先的结果）| `ap2` | `classic`
    #[serde(default = "default_mode")]
    pub mode: String,
    /// 重命名覆盖；`None` 或空串 = 透传发现到的设备名
    #[serde(default)]
    pub name: Option<String>,
    /// 记住的虚拟 IP（重新上线优先复用；被占用才重新分配）
    #[serde(default)]
    pub virtual_ip: Option<String>,
    /// 最近一次发现的 epoch 秒（池不足时按最旧淘汰偏好）
    #[serde(default)]
    pub last_seen: u64,
}

impl Default for DevicePrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: "auto".into(),
            name: None,
            virtual_ip: None,
            last_seen: 0,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct DevicesFile {
    #[serde(default)]
    pub devices: BTreeMap<String, DevicePrefs>,
}

fn devices_path() -> PathBuf {
    std::env::var("MIAIR_DEVICES")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/devices.json"))
}

pub fn load() -> DevicesFile {
    match std::fs::read(devices_path()) {
        Ok(bytes) => serde_json::from_slice::<DevicesFile>(&bytes).unwrap_or_default(),
        Err(_) => DevicesFile::default(),
    }
}

pub fn save(file: &DevicesFile) -> Result<(), String> {
    let path = devices_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// 读偏好 → 计算 → 写回的临界区（scheduler 与 Web 保存互斥）。
static FILE_LOCK: Mutex<()> = Mutex::new(());

fn with_lock<T>(f: impl FnOnce() -> T) -> T {
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

/// 虚拟 IP 池：`192.168.50.250` 起 `MIAIR_IP_COUNT`（默认 5）个。
pub fn pool() -> (String, u8) {
    let base = std::env::var("MIAIR_IP_BASE").unwrap_or_else(|_| "192.168.50.250".into());
    let count: u8 = std::env::var("MIAIR_IP_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|v: &u8| (1..=16).contains(v))
        .unwrap_or(5);
    (base, count)
}

pub fn pool_addrs(base: &str, count: u8) -> Vec<String> {
    let prefix = base.rsplit_once('.').map(|(p, _)| p.to_string());
    let last: u8 = base.rsplit('.').next().and_then(|s| s.parse().ok()).unwrap_or(250);
    (0..count)
        .map(|i| {
            let octet = last.saturating_add(i);
            match &prefix {
                Some(p) => format!("{p}.{octet}"),
                None => base.to_string(),
            }
        })
        .collect()
}

/// WebUI 展示用的单台设备视图（由本轮发现 + 偏好推导）。
#[derive(Clone, Debug)]
pub struct DeviceView {
    pub key: String,
    /// 生效名（重命名或透传）
    pub name: String,
    /// 发现到的原始名（用于 placeholder 与「恢复透传」提示）
    pub discovered_name: String,
    /// 生效模式提示：ap2 | classic（发现层推断，仅供参考）
    pub mode: String,
    /// 用户偏好：auto（每次实测）| ap2 | classic
    pub mode_pref: String,
    pub enabled: bool,
    /// 已分配虚拟 IP（未分配为空串）
    pub virtual_ip: String,
    /// 目标 `host:port`
    pub target: String,
    pub ip: String,
    pub port: u16,
    /// 原生米联设备（仅展示标注；用户要求 AirPlay 测试与 MiPlay 原生无关，
    /// 因此不再因此跳过桥接）
    pub native: bool,
    /// 协议提示：aircast / airplay1 / airplay2 / airplay2+raop
    pub protocol_hint: String,
    /// 最近一次投送前实测摘要（进程级，会话启动后才有）
    pub probe: Option<String>,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn effective_name(prefs: &DevicePrefs, discovered: &str, virtual_ip: &str) -> String {
    if let Some(name) = prefs.name.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        return name.to_string();
    }
    if !discovered.trim().is_empty() {
        return discovered.to_string();
    }
    format!(
        "MiAirPlay-{}",
        virtual_ip.rsplit('.').next().unwrap_or("")
    )
}

fn effective_mode(prefs: &DevicePrefs, discovered_mode: &str) -> String {
    match prefs.mode.as_str() {
        "ap2" | "classic" => prefs.mode.clone(),
        _ => {
            if discovered_mode == "classic" {
                "classic".into()
            } else {
                "ap2".into()
            }
        }
    }
}

/// 由本轮发现推导期望实例与设备视图，并把虚拟 IP 分配/最近发现时间写回偏好。
///
/// 返回 (期望实例, 设备视图, 警告)。只有 `enabled` 的设备产出实例；
/// 未启用的设备仍出现在视图里（置灰）并保留偏好。
pub fn compute(
    discovered: &[SeenSpeaker],
    file: &mut DevicesFile,
    control_port: u16,
) -> (Vec<InstanceConfig>, Vec<DeviceView>, Vec<String>) {
    let now = now_epoch();
    let (base, count) = pool();
    let pool = pool_addrs(&base, count);

    // 本轮出现设备的 key 集合（用于识别「不在本轮」的旧偏好）
    let present: Vec<&str> = discovered.iter().map(|d| d.instance_key.as_str()).collect();

    // 先占位：本轮设备的记忆 IP（同一个 IP 只归属一台，先到先得）
    let mut assigned: BTreeMap<String, String> = BTreeMap::new(); // virtual_ip -> key
    for d in discovered {
        if let Some(prefs) = file.devices.get(&d.instance_key) {
            if let Some(ip) = prefs.virtual_ip.as_deref() {
                if pool.contains(&ip.to_string()) && !assigned.contains_key(ip) {
                    assigned.insert(ip.to_string(), d.instance_key.clone());
                }
            }
        }
    }
    // 离线设备的记忆 IP 作为「软预留」（池够用时保留给它们回归复用）
    let mut soft_reserved: Vec<(u64, String)> = Vec::new(); // (last_seen, ip)
    for (key, prefs) in file.devices.iter() {
        if present.contains(&key.as_str()) {
            continue;
        }
        if let Some(ip) = prefs.virtual_ip.as_deref() {
            if pool.contains(&ip.to_string()) && !assigned.contains_key(ip) {
                soft_reserved.push((prefs.last_seen, ip.to_string()));
            }
        }
    }

    let mut desired = Vec::new();
    let mut views = Vec::new();
    let mut warnings = Vec::new();

    for d in discovered {
        // 原生米联（如小米电视）仍按 AirPlay 桥接：用户要测的是 AirPlay 支持，
        // 与设备是否原生支持米联无关；native 仅作 UI 标注。
        let prefs = file.devices.entry(d.instance_key.clone()).or_default();
        prefs.last_seen = now;

        // 虚拟 IP：优先复用记忆值，其次池内最低空闲（软预留仅在池够用时避开）
        let mut virtual_ip = prefs
            .virtual_ip
            .as_deref()
            .filter(|ip| pool.contains(&ip.to_string()))
            .filter(|ip| assigned.get(*ip).map(|k| k == &d.instance_key).unwrap_or(true))
            .unwrap_or("")
            .to_string();
        if virtual_ip.is_empty() {
            let free: Option<String> = pool
                .iter()
                .find(|ip| !assigned.contains_key(*ip) && !soft_reserved.iter().any(|(_, r)| r == *ip))
                .cloned();
            let free = free.or_else(|| {
                // 池不足：淘汰最旧的离线预留
                let victim = soft_reserved
                    .iter()
                    .min_by_key(|(seen, _)| *seen)
                    .map(|(_, ip)| ip.clone());
                if let Some(ip) = victim {
                    soft_reserved.retain(|(_, r)| r != &ip);
                    pool.iter().find(|cand| **cand == ip).cloned()
                } else {
                    None
                }
            });
            match free {
                Some(ip) => {
                    virtual_ip = ip;
                    assigned.insert(virtual_ip.clone(), d.instance_key.clone());
                }
                None => {
                    warnings.push(format!("虚拟 IP 池已耗尽，{} 无法桥接", d.name));
                    continue;
                }
            }
        } else {
            assigned.insert(virtual_ip.clone(), d.instance_key.clone());
        }
        if assigned.get(&virtual_ip) != Some(&d.instance_key) {
            assigned.insert(virtual_ip.clone(), d.instance_key.clone());
        }
        prefs.virtual_ip = Some(virtual_ip.clone());

        let name = effective_name(prefs, &d.name, &virtual_ip);
        let mode = effective_mode(prefs, d.mode);
        let target = format!("{}:{}", d.ip, d.port);

        views.push(DeviceView {
            key: d.instance_key.clone(),
            name: name.clone(),
            discovered_name: d.name.clone(),
            mode: mode.clone(),
            mode_pref: prefs.mode.clone(),
            enabled: prefs.enabled,
            virtual_ip: virtual_ip.clone(),
            target: target.clone(),
            ip: d.ip.clone(),
            port: d.port,
            native: d.native,
            protocol_hint: d.hint.to_string(),
            probe: crate::audio::last_probe(&target),
        });

        if !prefs.enabled {
            continue;
        }
        // 方案前缀：auto=每次实测（用户要求）；ap2/classic=用户显式指定。
        let ap2_target = match prefs.mode.as_str() {
            "classic" => format!("classic://{target}"),
            "ap2" => format!("ap2://{target}"),
            _ => format!("auto://{target}"),
        };
        desired.push(InstanceConfig {
            name,
            address: virtual_ip,
            port: control_port,
            ap2_target: Some(ap2_target),
        });
    }

    // 偏好表膨胀保护：保留本轮设备 + 最近 64 台离线设备
    if file.devices.len() > 128 {
        let mut stale: Vec<(u64, String)> = file
            .devices
            .iter()
            .filter(|(k, _)| !present.contains(&k.as_str()))
            .map(|(k, p)| (p.last_seen, k.clone()))
            .collect();
        stale.sort_by_key(|(seen, _)| *seen);
        for (_, key) in stale.into_iter().take(file.devices.len() - 128) {
            file.devices.remove(&key);
        }
    }

    (desired, views, warnings)
}

/// 重新计算并落盘（调度器与 Web 保存共用的唯一入口）。
pub fn recalc(control_port: u16) -> (Vec<InstanceConfig>, Vec<DeviceView>, Vec<String>) {
    with_lock(|| {
        let mut file = load();
        let snapshot = crate::discovery::airplay_browse::snapshot();
        let (desired, views, warnings) = compute(&snapshot, &mut file, control_port);
        if let Err(e) = save(&file) {
            log::warn!("设备偏好写盘失败: {e}");
        }
        (desired, views, warnings)
    })
}

/// 只读取设备视图（不改变分配状态；供 GET /api/devices 使用）。
pub fn views(control_port: u16) -> Vec<DeviceView> {
    with_lock(|| {
        let mut file = load();
        let snapshot = crate::discovery::airplay_browse::snapshot();
        let (_, views, _) = compute(&snapshot, &mut file, control_port);
        let _ = save(&file);
        views
    })
}

/// 应用 WebUI 提交的偏好（只接受当前发现列表里的 key），随后重算并落盘。
pub fn apply_prefs(
    items: &[serde_json::Value],
    control_port: u16,
) -> (Vec<InstanceConfig>, Vec<DeviceView>, Vec<String>) {
    with_lock(|| {
        let mut file = load();
        let snapshot = crate::discovery::airplay_browse::snapshot();
        let keys: Vec<&str> = snapshot.iter().map(|d| d.instance_key.as_str()).collect();
        for item in items {
            let Some(key) = item.get("key").and_then(|v| v.as_str()) else {
                continue;
            };
            if !keys.contains(&key) {
                continue; // 只接受本轮发现到的设备
            }
            let prefs = file.devices.entry(key.to_string()).or_default();
            if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                let trimmed = name.trim();
                prefs.name = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
            }
            if let Some(mode) = item.get("mode").and_then(|v| v.as_str()) {
                if matches!(mode, "auto" | "ap2" | "classic") {
                    prefs.mode = mode.to_string();
                }
            }
            if let Some(enabled) = item.get("enabled").and_then(|v| v.as_bool()) {
                prefs.enabled = enabled;
            }
        }
        let (desired, views, warnings) = compute(&snapshot, &mut file, control_port);
        if let Err(e) = save(&file) {
            log::warn!("设备偏好写盘失败: {e}");
        }
        (desired, views, warnings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(key: &str, name: &str, ip: &str, port: u16, mode: &'static str) -> SeenSpeaker {
        SeenSpeaker {
            name: name.into(),
            instance_key: format!("{key}@{ip}"),
            ip: ip.into(),
            port,
            mode,
            hint: "airplay1",
            native: false,
            online: true,
            last_seen: 0,
        }
    }

    #[test]
    fn pool_allocates_lowest_free() {
        assert_eq!(
            pool_addrs("192.168.50.250", 3),
            vec!["192.168.50.250", "192.168.50.251", "192.168.50.252"]
        );
        let mut file = DevicesFile::default();
        let found = vec![seen("A", "A", "192.168.50.10", 5000, "ap2")];
        let (desired, views, warnings) = compute(&found, &mut file, 8899);
        assert!(warnings.is_empty());
        assert_eq!(desired.len(), 1);
        assert_eq!(desired[0].address, "192.168.50.250");
        assert_eq!(views[0].virtual_ip, "192.168.50.250");
        assert_eq!(file.devices.len(), 1);
    }

    #[test]
    fn virtual_ip_reused_after_offline() {
        let mut file = DevicesFile::default();
        let first = vec![seen("A", "音箱", "192.168.50.10", 5000, "ap2")];
        let _ = compute(&first, &mut file, 8899);
        let ip = file.devices.values().next().unwrap().virtual_ip.clone();
        // 离线一轮（发现列表为空）→ 偏好保留
        let (desired, views, _) = compute(&[], &mut file, 8899);
        assert!(desired.is_empty());
        assert!(views.is_empty());
        assert_eq!(file.devices.len(), 1);
        // 回归 → 复用原 IP
        let (desired, _, _) = compute(&first, &mut file, 8899);
        assert_eq!(desired[0].address, ip.unwrap());
    }

    #[test]
    fn duplicate_ip_prefs_are_separated() {
        let mut file = DevicesFile::default();
        file.devices.insert(
            "A@192.168.50.10".into(),
            DevicePrefs {
                virtual_ip: Some("192.168.50.250".into()),
                ..Default::default()
            },
        );
        file.devices.insert(
            "B@192.168.50.11".into(),
            DevicePrefs {
                virtual_ip: Some("192.168.50.250".into()), // 冲突记忆
                ..Default::default()
            },
        );
        let found = vec![
            seen("A", "A", "192.168.50.10", 5000, "ap2"),
            seen("B", "B", "192.168.50.11", 5000, "ap2"),
        ];
        let (desired, _, _) = compute(&found, &mut file, 8899);
        let ips: Vec<&str> = desired.iter().map(|c| c.address.as_str()).collect();
        assert_eq!(ips.len(), 2);
        assert_ne!(ips[0], ips[1]);
    }

    #[test]
    fn rename_and_passthrough() {
        let mut file = DevicesFile::default();
        let found = vec![seen("A", "客厅音箱", "192.168.50.10", 5000, "ap2")];
        let (desired, views, _) = compute(&found, &mut file, 8899);
        assert_eq!(desired[0].name, "客厅音箱"); // 默认透传
        assert_eq!(views[0].discovered_name, "客厅音箱");

        file.devices.get_mut("A@192.168.50.10").unwrap().name = Some("我的音箱".into());
        let (desired, views, _) = compute(&found, &mut file, 8899);
        assert_eq!(desired[0].name, "我的音箱");
        assert_eq!(views[0].discovered_name, "客厅音箱");

        // 清空重命名 → 回到透传
        file.devices.get_mut("A@192.168.50.10").unwrap().name = None;
        let (desired, _, _) = compute(&found, &mut file, 8899);
        assert_eq!(desired[0].name, "客厅音箱");
    }

    #[test]
    fn mode_override_and_default() {
        let mut file = DevicesFile::default();
        let found = vec![seen("A", "A", "192.168.50.10", 5000, "classic")];
        // 默认 auto → 每次实测（auto:// 前缀）
        let (desired, _, _) = compute(&found, &mut file, 8899);
        assert_eq!(
            desired[0].ap2_target.as_deref(),
            Some("auto://192.168.50.10:5000")
        );
        file.devices.get_mut("A@192.168.50.10").unwrap().mode = "classic".into();
        let (desired, _, _) = compute(&found, &mut file, 8899);
        assert_eq!(
            desired[0].ap2_target.as_deref(),
            Some("classic://192.168.50.10:5000")
        );
        file.devices.get_mut("A@192.168.50.10").unwrap().mode = "ap2".into();
        let (desired, _, _) = compute(&found, &mut file, 8899);
        assert_eq!(
            desired[0].ap2_target.as_deref(),
            Some("ap2://192.168.50.10:5000")
        );
    }

    #[test]
    fn disabled_device_has_no_instance_but_keeps_view() {
        let mut file = DevicesFile::default();
        let found = vec![seen("A", "A", "192.168.50.10", 5000, "ap2")];
        let _ = compute(&found, &mut file, 8899);
        file.devices.get_mut("A@192.168.50.10").unwrap().enabled = false;
        let (desired, views, _) = compute(&found, &mut file, 8899);
        assert!(desired.is_empty());
        assert_eq!(views.len(), 1);
        assert!(!views[0].enabled);
    }

    #[test]
    fn pool_exhaustion_warns_and_skips() {
        std::env::set_var("MIAIR_IP_COUNT", "2");
        let mut file = DevicesFile::default();
        let found = vec![
            seen("A", "A", "192.168.50.10", 5000, "ap2"),
            seen("B", "B", "192.168.50.11", 5000, "ap2"),
            seen("C", "C", "192.168.50.12", 5000, "ap2"),
        ];
        let (desired, views, warnings) = compute(&found, &mut file, 8899);
        assert_eq!(desired.len(), 2);
        assert_eq!(views.len(), 2);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("池已耗尽"));
        std::env::remove_var("MIAIR_IP_COUNT");
    }
}
