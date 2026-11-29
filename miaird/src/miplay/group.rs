//! P13 多设备同步：组时间线（`GroupTimeline`）。
//!
//! 背景（`docs/04-miplay-protocol.md` §8.2）：MiPlay 的时间线完全压在发送端，
//! 组内所有成员共享一条媒体时间线和一个**组级 TIME_OFFSET**；TIME_OFFSET 单次
//! 选值提交后运行期不再抖动，迟到成员直接复用已提交值（带单调 ordinal 防回滚）。
//!
//! 本模块把该语义落到「虚拟音箱群」这一侧：
//!
//! - 组键 = 手机源 IP（同一台手机投给多个虚拟音箱即视为同组）；
//! - 第一个收到 `TIME_OFFSET` 的成员锁定 `(kind, media_position)` 的候选值，并记录
//!   **提交时刻** `at_us`；后续成员复用同一值 + 同一 `at_us`，因此所有成员的播放
//!   截止时刻 `deadline_us = at_us + clamp(value_us)` 完全一致（同步由构造保证）；
//! - `ordinal` 单调递增，旧代次候选不能回滚已提交值；
//! - 每个成员首个 PCM 释放时刻记录在案，`skew_us = first_output_us - deadline_us`
//!   即客观同步误差，由 `GET /api/group` 暴露给验收脚本与 WebUI。
//!
//! 时钟：进程级单调 `Instant` 起点，`now_us()` 返回相对微秒（只在本进程内有意义，
//! 与手机侧 40B 校时的 Stopwatch 微秒同量级，用于比较偏差而非绝对时间）。

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// TIME_OFFSET 提交类别（对应协议 §8.2 的 kind 枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommitKind {
    /// 首帧 TIME_OFFSET（PLAY 之后）。
    Initial,
    /// 传输恢复（重连后）。
    TransportRecovery,
    /// 显式 Resume。
    Resume,
    /// 组级 Resume 广播。
    GroupResume,
}

impl CommitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CommitKind::Initial => "initial",
            CommitKind::TransportRecovery => "transport-recovery",
            CommitKind::Resume => "resume",
            CommitKind::GroupResume => "group-resume",
        }
    }

    /// 协议 §8.2 的 kind 编码，用于 `commits_by_key` 键。
    pub fn code(self) -> u8 {
        match self {
            CommitKind::Initial => 0,
            CommitKind::TransportRecovery => 1,
            CommitKind::Resume => 2,
            CommitKind::GroupResume => 3,
        }
    }
}

/// 组内允许的最大播放提前量（3 s）。超出部分截断，避免异常 TIME_OFFSET
/// 把首帧推迟到不可接受的位置；负值视为 0（立即播放）。
pub const MAX_LEAD_US: i64 = 3_000_000;

/// 组提交的最大有效寿命（30 s）。超过此寿命的提交视为上一投送会话的残留，
/// 迟到成员不得复用其 deadline——否则切回本机再投时首帧时刻与旧 deadline 相差
/// 分钟级，客观同步误差被放大到 10^5 µs 量级（真机 2026-11-28：165 s）。
pub const STALE_COMMIT_US: i64 = 30_000_000;

/// 判断提交是否陈旧（相对 now）。进程单调时钟不回退，故直接相减。
fn is_stale_commit(at_us: i64, now_us: i64) -> bool {
    now_us.saturating_sub(at_us) > STALE_COMMIT_US
}

/// 已提交的组时间偏移。
#[derive(Clone, Copy, Debug)]
pub struct Commit {
    /// 原始 `TimeOffset` 头数值（微秒）。
    pub value_us: i64,
    /// 提交类别。
    pub kind: CommitKind,
    /// 媒体位置（AU 序号；未知时 0）。
    pub media_position: u64,
    /// 提交时的组代次。
    pub generation: u64,
    /// 单调递增的提交序号。
    pub ordinal: u64,
    /// 提交时刻（`now_us()`）。
    pub at_us: i64,
    /// 播放截止时刻 = `at_us + clamp(value_us)`。
    pub deadline_us: i64,
}

impl Commit {
    pub fn to_json(self) -> Value {
        json!({
            "value_us": self.value_us,
            "kind": self.kind.as_str(),
            "media_position": self.media_position,
            "generation": self.generation,
            "ordinal": self.ordinal,
            "at_us": self.at_us,
            "deadline_us": self.deadline_us,
        })
    }
}

/// 单个成员（虚拟音箱实例）的观测状态。
#[derive(Clone, Debug)]
pub struct MemberState {
    pub label: String,
    pub joined_at_us: i64,
    pub last_seen_us: i64,
    /// 本成员应当释放首帧的时刻（= 组提交的 deadline）。
    pub deadline_us: Option<i64>,
    /// 本成员实际释放首帧的时刻。
    pub first_output_us: Option<i64>,
    /// 客观同步误差 `first_output_us - deadline_us`（负值=提前）。
    pub skew_us: Option<i64>,
    /// 应答的 40B 校时包数量。
    pub sync_answers: u64,
    /// 收到的 TIME_OFFSET 次数（含复用）。
    pub commits: u64,
    /// 最近一次收到的 `TimeOffset` 原始值。
    pub last_time_offset_us: Option<i64>,
}

impl MemberState {
    fn new(label: &str, now_us: i64) -> Self {
        Self {
            label: label.to_string(),
            joined_at_us: now_us,
            last_seen_us: now_us,
            deadline_us: None,
            first_output_us: None,
            skew_us: None,
            sync_answers: 0,
            commits: 0,
            last_time_offset_us: None,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "label": self.label,
            "joined_at_us": self.joined_at_us,
            "last_seen_us": self.last_seen_us,
            "deadline_us": self.deadline_us,
            "first_output_us": self.first_output_us,
            "skew_us": self.skew_us,
            "sync_answers": self.sync_answers,
            "commits": self.commits,
            "last_time_offset_us": self.last_time_offset_us,
        })
    }
}

/// 一个投送组。
#[derive(Debug)]
pub struct GroupState {
    pub key: String,
    pub generation: u64,
    pub ordinal: u64,
    /// 当前生效的组级偏移。
    pub commit: Option<Commit>,
    /// `(kind 编码, media_position)` → 该位置已锁定的提交。
    pub commits_by_key: BTreeMap<(u8, u64), Commit>,
    pub members: BTreeMap<String, MemberState>,
    pub pause_count: u64,
    pub resume_count: u64,
}

impl GroupState {
    fn new(key: &str) -> Self {
        Self {
            key: key.to_string(),
            generation: 0,
            ordinal: 0,
            commit: None,
            commits_by_key: BTreeMap::new(),
            members: BTreeMap::new(),
            pause_count: 0,
            resume_count: 0,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut members: Vec<Value> = self.members.values().map(|m| m.to_json()).collect();
        members.sort_by(|a, b| {
            let ka = a.get("label").and_then(|v| v.as_str()).unwrap_or("");
            let kb = b.get("label").and_then(|v| v.as_str()).unwrap_or("");
            ka.cmp(kb)
        });
        let mut skews: Vec<i64> = self
            .members
            .values()
            .filter_map(|m| m.skew_us)
            .collect();
        skews.sort_unstable();
        let max_abs_skew = skews
            .iter()
            .map(|s| s.unsigned_abs() as i64)
            .max()
            .unwrap_or(0);
        let spread = match (skews.first(), skews.last()) {
            (Some(lo), Some(hi)) => hi - lo,
            _ => 0,
        };
        json!({
            "key": self.key,
            "generation": self.generation,
            "ordinal": self.ordinal,
            "commit": self.commit.map(|c| c.to_json()),
            "members": members,
            "member_count": self.members.len(),
            "pause_count": self.pause_count,
            "resume_count": self.resume_count,
            "skew_max_abs_us": max_abs_skew,
            "skew_spread_us": spread,
        })
    }
}

/// 成员句柄：把一个 WFD 会话绑定到组。
#[derive(Clone, Debug)]
pub struct GroupMember {
    pub key: String,
    pub member: String,
}

impl GroupMember {
    pub fn new(key: impl Into<String>, member: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            member: member.into(),
        }
    }
}

fn clock() -> &'static Instant {
    static CLOCK: OnceLock<Instant> = OnceLock::new();
    CLOCK.get_or_init(Instant::now)
}

/// 进程级单调时钟，单位微秒。
pub fn now_us() -> i64 {
    clock().elapsed().as_micros() as i64
}

fn groups() -> &'static Mutex<BTreeMap<String, GroupState>> {
    static GROUPS: OnceLock<Mutex<BTreeMap<String, GroupState>>> = OnceLock::new();
    GROUPS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, BTreeMap<String, GroupState>> {
    // 组状态是纯观测+调度数据，锁内不做阻塞操作；中毒时继续使用内部数据
    groups().lock().unwrap_or_else(|e| e.into_inner())
}

/// 组内成员的输出控制通道注册表：Pause/Resume 是唯一组广播命令族（协议 §8.3）。
/// 手机只对「恢复播放的那一路」会话发 Resume（真机 2026-11-28 验证），同一组的
/// 其他成员会永远停在暂停态——所以任一成员收到 Pause/Resume 都必须广播全组。
fn ctls() -> &'static Mutex<BTreeMap<(String, String), crate::audio::OutputCtl>> {
    static CTLS: OnceLock<Mutex<BTreeMap<(String, String), crate::audio::OutputCtl>>> =
        OnceLock::new();
    CTLS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// 会话建立时注册本成员的输出控制通道（tcp.rs 调用）。
pub fn register_ctl(key: &str, member: &str, ctl: crate::audio::OutputCtl) {
    ctls()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((key.to_string(), member.to_string()), ctl);
}

/// 会话结束时注销（防止陈旧通道把停止指令发给已退出的任务）。
pub fn unregister_ctl(key: &str, member: &str) {
    ctls()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(key.to_string(), member.to_string()));
}

/// 组广播 Pause/Resume：把控制落到同组**所有已注册成员**的输出通道。
/// 返回广播到的成员数；同时递增组代次（§8.3 generation++）。
pub fn broadcast_control(key: &str, paused: bool, origin: Option<&str>) -> usize {
    let kind = if paused {
        CommitKind::Initial
    } else {
        CommitKind::GroupResume
    };
    let generation = bump_generation(key, kind);
    let map = ctls().lock().unwrap_or_else(|e| e.into_inner());
    let mut n = 0usize;
    for ((k, member), ctl) in map.iter() {
        if k != key {
            continue;
        }
        if let Some(origin) = origin {
            if member == origin {
                continue; // 发起者已自行调用过，避免重复
            }
        }
        if paused {
            ctl.pause();
        } else {
            ctl.resume();
        }
        n += 1;
        log::info!(
            "P13 组控制广播: {} → 成员 {member}（组 {key}，代次 {generation}）",
            if paused { "PAUSE" } else { "RESUME" }
        );
    }
    n
}

/// DACP 远程控制：把所有**当前已注册**的成员输出通道置为暂停/恢复。
///
/// 与 `broadcast_control` 的区别：后者面向「同一组」（键=手机 IP）且要递增
/// 组代次；DACP 是接收端（Shairport4w 等）发来的、无组语义的全局遥控指令，
/// 目标是"让本机正在播放的输出停下来/继续"。返回影响到的成员数。
pub fn control_all(paused: bool) -> usize {
    let map = ctls().lock().unwrap_or_else(|e| e.into_inner());
    let mut n = 0usize;
    for ((_key, member), ctl) in map.iter() {
        if paused {
            ctl.pause();
        } else {
            ctl.resume();
        }
        n += 1;
        log::info!(
            "DACP 远程控制: {} → 成员 {member}",
            if paused { "PAUSE" } else { "RESUME" }
        );
    }
    n
}

/// 计算播放截止时刻：`at_us + clamp(value_us, 0, MAX_LEAD_US)`。
pub fn deadline_from(at_us: i64, value_us: i64) -> i64 {
    at_us + value_us.clamp(0, MAX_LEAD_US)
}

/// 组当前成员数（组不存在则为 0）。
///
/// 用于输出任务选择启动策略：仅单成员会话才启用「预缓冲」类会改变
/// 首帧时刻的行为（多成员组是首帧对齐开环同步，见 `media.rs`）。
pub fn member_count(key: &str) -> usize {
    lock().get(key).map(|g| g.members.len()).unwrap_or(0)
}

/// 成员加入组（幂等）。
pub fn join(key: &str, member: &str) {
    let now = now_us();
    let mut map = lock();
    let group = map
        .entry(key.to_string())
        .or_insert_with(|| GroupState::new(key));
    let entry = group
        .members
        .entry(member.to_string())
        .or_insert_with(|| MemberState::new(member, now));
    entry.last_seen_us = now;
    log::debug!(
        "组 {key}: 成员 {member} 已加入（当前 {} 个成员）",
        group.members.len()
    );
}

/// 成员离开组；组内无成员时销毁该组。
pub fn leave(key: &str, member: &str) {
    let mut map = lock();
    if let Some(group) = map.get_mut(key) {
        if group.members.remove(member).is_some() {
            log::debug!(
                "组 {key}: 成员 {member} 已离开（剩余 {} 个成员）",
                group.members.len()
            );
        }
        if group.members.is_empty() {
            map.remove(key);
            log::debug!("组 {key}: 无成员，已销毁");
        }
    }
}

/// 提交（或复用）组级 TIME_OFFSET。
///
/// - 同一 `(kind, media_position)` 已有提交 → 直接复用，保证迟到成员与先到成员
///   使用同一个 `at_us` 与同一个值（这是"同步由构造保证"的关键）；
/// - 新位置 → 生成新提交，`ordinal` 单调递增；若新 `ordinal` 不大于当前生效提交
///   的 `ordinal` 则忽略（防回滚）。
pub fn commit_time_offset(
    key: &str,
    member: &str,
    kind: CommitKind,
    media_position: u64,
    candidate_us: i64,
) -> Commit {
    let now = now_us();
    let mut map = lock();
    let group = map
        .entry(key.to_string())
        .or_insert_with(|| GroupState::new(key));
    let slot = (kind.code(), media_position);
    // 陈旧提交（跨会话残留）不得复用：其 at_us 来自上一次投送，deadline 早已过期，
    // 新会话成员复用后 skew 会被放大到分钟级。只复用新鲜提交。
    let reuse = group
        .commits_by_key
        .get(&slot)
        .copied()
        .filter(|c| !is_stale_commit(c.at_us, now));
    let commit = if let Some(existing) = reuse {
        existing
    } else {
        group.ordinal += 1;
        let commit = Commit {
            value_us: candidate_us,
            kind,
            media_position,
            generation: group.generation,
            ordinal: group.ordinal,
            at_us: now,
            deadline_us: deadline_from(now, candidate_us),
        };
        group.commits_by_key.insert(slot, commit);
        // 仅当新提交序号更大时替换生效值
        let replace = group.commit.map(|c| commit.ordinal > c.ordinal).unwrap_or(true);
        if replace {
            group.commit = Some(commit);
        }
        log::info!(
            "组 {key}: 提交组级 TIME_OFFSET（{} @ 位置 {media_position}）= {}µs，\
             截止时刻 {}µs（ordinal {}，代次 {}）",
            kind.as_str(),
            commit.value_us,
            commit.deadline_us,
            commit.ordinal,
            commit.generation
        );
        commit
    };
    let entry = group
        .members
        .entry(member.to_string())
        .or_insert_with(|| MemberState::new(member, now));
    entry.last_seen_us = now;
    entry.commits += 1;
    entry.last_time_offset_us = Some(candidate_us);
    entry.deadline_us = Some(commit.deadline_us);
    commit
}

/// 查询某成员当前的播放截止时刻。
pub fn deadline(key: &str, member: &str) -> Option<i64> {
    let map = lock();
    map.get(key)
        .and_then(|g| g.members.get(member))
        .and_then(|m| m.deadline_us)
}

/// 等待到组播放截止时刻；返回实际等待的微秒数（负值=已经迟到，不等待）。
///
/// `max_wait` 限定最长等待，避免异常值把首帧卡死；`timeout` 用于在没有提交时
/// 轮询等待（TIME_OFFSET 可能晚于首帧 PCM 到达）。
pub async fn wait_for_deadline(
    member: &GroupMember,
    timeout: Duration,
    max_wait: Duration,
) -> Option<i64> {
    let start = Instant::now();
    loop {
        if let Some(deadline_us) = deadline(&member.key, &member.member) {
            let now = now_us();
            let delta = deadline_us - now;
            if delta <= 0 {
                return Some(delta);
            }
            let wait_us = (delta as u64).min(max_wait.as_micros() as u64);
            tokio::time::sleep(Duration::from_micros(wait_us)).await;
            return Some(deadline_us - now);
        }
        if start.elapsed() >= timeout {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// 记录成员释放首帧的时刻，返回客观同步误差（`first_output - deadline`）。
pub fn note_first_output(key: &str, member: &str) -> Option<i64> {
    let now = now_us();
    let mut map = lock();
    let group = map.get_mut(key)?;
    let entry = group.members.get_mut(member)?;
    if entry.first_output_us.is_some() {
        return entry.skew_us;
    }
    entry.first_output_us = Some(now);
    let skew = entry.deadline_us.map(|d| now - d);
    entry.skew_us = skew;
    entry.last_seen_us = now;
    match skew {
        Some(skew) => log::info!(
            "组 {key}: 成员 {member} 首帧释放于 {now}µs，截止 {}µs，同步误差 {skew}µs",
            entry.deadline_us.unwrap_or(0)
        ),
        None => log::info!("组 {key}: 成员 {member} 首帧释放于 {now}µs（无组提交，跳过同步误差）"),
    }
    skew
}

/// 记录一次 40B 校时应答。
pub fn note_sync_answer(key: &str, member: &str) {
    let now = now_us();
    let mut map = lock();
    let group = map
        .entry(key.to_string())
        .or_insert_with(|| GroupState::new(key));
    let entry = group
        .members
        .entry(member.to_string())
        .or_insert_with(|| MemberState::new(member, now));
    entry.sync_answers += 1;
    entry.last_seen_us = now;
}

/// 组代次递增（Pause/Resume 广播时调用），返回新代次。
pub fn bump_generation(key: &str, kind: CommitKind) -> u64 {
    let mut map = lock();
    let group = map
        .entry(key.to_string())
        .or_insert_with(|| GroupState::new(key));
    group.generation += 1;
    match kind {
        CommitKind::Resume | CommitKind::GroupResume => group.resume_count += 1,
        CommitKind::Initial | CommitKind::TransportRecovery => group.pause_count += 1,
    }
    log::info!(
        "组 {key}: 代次递增到 {}（{}）",
        group.generation,
        kind.as_str()
    );
    group.generation
}

/// 组快照（`GET /api/group`）。
pub fn snapshot() -> Value {
    let map = lock();
    let groups: Vec<Value> = map.values().map(|g| g.to_json()).collect();
    json!({
        "now_us": now_us(),
        "group_count": map.len(),
        "groups": groups,
    })
}

/// 清空全部组状态（测试/重载用）。
pub fn reset() {
    lock().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniq(tag: &str) -> String {
        format!("{tag}-{}", now_us())
    }

    #[test]
    fn deadline_clamps_lead() {
        assert_eq!(deadline_from(1_000, -50), 1_000);
        assert_eq!(deadline_from(1_000, 0), 1_000);
        assert_eq!(deadline_from(1_000, 250_000), 251_000);
        assert_eq!(deadline_from(1_000, MAX_LEAD_US + 5), 1_000 + MAX_LEAD_US);
    }

    #[test]
    fn stale_commit_detection_boundary() {
        // 恰好等于寿命上限仍视为新鲜（不复用条件为严格大于）
        assert!(!is_stale_commit(1_000, 1_000 + STALE_COMMIT_US));
        // 超过寿命上限即陈旧——跨会话残留的旧 deadline 必须被丢弃
        assert!(is_stale_commit(1_000, 1_000 + STALE_COMMIT_US + 1));
        // 真机观测的 165 s 差距远超阈值
        assert!(is_stale_commit(3_341_719, 168_481_749));
        // 时钟不回退，负差值不判陈旧
        assert!(!is_stale_commit(1_000, 500));
    }

    #[test]
    fn commit_locks_first_candidate_and_reuses() {
        let key = uniq("group-reuse");
        let c1 = commit_time_offset(&key, "m1", CommitKind::Initial, 0, 120_000);
        let c2 = commit_time_offset(&key, "m2", CommitKind::Initial, 0, 999_999);
        assert_eq!(c1.value_us, 120_000);
        assert_eq!(c2.value_us, 120_000, "迟到成员必须复用首个候选值");
        assert_eq!(c1.at_us, c2.at_us, "所有成员共享同一提交时刻");
        assert_eq!(c1.deadline_us, c2.deadline_us);
        assert_eq!(deadline(&key, "m2"), Some(c1.deadline_us));
        leave(&key, "m1");
        leave(&key, "m2");
    }

    #[test]
    fn new_media_position_advances_ordinal() {
        let key = uniq("group-ordinal");
        let c1 = commit_time_offset(&key, "m1", CommitKind::Initial, 0, 10_000);
        let c2 = commit_time_offset(&key, "m1", CommitKind::Resume, 0, 20_000);
        assert!(c2.ordinal > c1.ordinal);
        assert_eq!(c2.value_us, 20_000);
        leave(&key, "m1");
    }

    #[test]
    fn first_output_records_skew() {
        let key = uniq("group-skew");
        let c = commit_time_offset(&key, "m1", CommitKind::Initial, 0, 0);
        let skew = note_first_output(&key, "m1").expect("skew");
        assert!(skew >= 0, "截止时刻已过，误差应为非负：{skew}");
        // 重复调用不覆盖首次记录
        let again = note_first_output(&key, "m1").expect("skew again");
        assert_eq!(skew, again);
        let snap = snapshot();
        let groups = snap.get("groups").and_then(|v| v.as_array()).expect("groups");
        let group = groups
            .iter()
            .find(|g| g.get("key").and_then(|v| v.as_str()) == Some(key.as_str()))
            .expect("group present");
        assert_eq!(group.get("member_count").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(
            group.get("commit").and_then(|c| c.get("value_us")).and_then(|v| v.as_i64()),
            Some(c.value_us)
        );
        leave(&key, "m1");
    }

    #[test]
    fn bump_generation_counts_control_families() {
        let key = uniq("group-gen");
        join(&key, "m1");
        let g1 = bump_generation(&key, CommitKind::Resume);
        let g2 = bump_generation(&key, CommitKind::Initial);
        assert_eq!(g2, g1 + 1);
        let snap = snapshot();
        let groups = snap.get("groups").and_then(|v| v.as_array()).expect("groups");
        let group = groups
            .iter()
            .find(|g| g.get("key").and_then(|v| v.as_str()) == Some(key.as_str()))
            .expect("group present");
        assert_eq!(group.get("resume_count").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(group.get("pause_count").and_then(|v| v.as_u64()), Some(1));
        leave(&key, "m1");
    }

    #[tokio::test]
    async fn wait_for_deadline_returns_immediately_without_commit() {
        let member = GroupMember::new(uniq("group-wait"), "m1");
        join(&member.key, &member.member);
        let started = Instant::now();
        let out = wait_for_deadline(&member, Duration::from_millis(30), Duration::from_millis(5)).await;
        assert!(out.is_none(), "无提交时应超时返回 None");
        assert!(started.elapsed() >= Duration::from_millis(25));
        leave(&member.key, &member.member);
    }

    #[tokio::test]
    async fn wait_for_deadline_waits_until_deadline() {
        let member = GroupMember::new(uniq("group-wait2"), "m1");
        join(&member.key, &member.member);
        commit_time_offset(&member.key, &member.member, CommitKind::Initial, 0, 60_000);
        let started = Instant::now();
        let waited = wait_for_deadline(&member, Duration::from_millis(100), Duration::from_millis(500)).await;
        assert!(waited.is_some());
        assert!(started.elapsed() >= Duration::from_millis(40), "应至少等待大部分提前量");
        leave(&member.key, &member.member);
    }
}
