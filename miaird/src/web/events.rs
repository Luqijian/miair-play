//! EventBus（P10 §6.3）：WebUI 的全部事件/日志/活动信号收拢点。
//!
//! - `events`（100 条环形缓冲）+ `logs`（200 条环形缓冲）：`emit` / `push_log`
//!   写入，dashboard 读聚合。
//! - `sessions`（活动会话计数）与 `media_since`（最近一次 PCM/会话活动时刻）、
//!   `pcm_peak`：/api/health 的 lastPcmSecondsAgo 与 dashboard 的会话/峰值读取。
//!
//! 有界 VecDeque + Mutex 沿用 P6 既有模式，行为不变；`AppState` 只通过本
//! 结构读写这些信号，路由层不再直接持有缓冲。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

pub(crate) const MAX_EVENTS: usize = 100;
pub(crate) const MAX_LOGS: usize = 200;

#[derive(Clone)]
pub(crate) struct EventEntry {
    pub time: String,
    pub level: String,
    pub title: String,
    pub detail: String,
}

#[derive(Clone)]
pub(crate) struct LogEntry {
    pub time: String,
    pub level: String,
    pub module: String,
    pub message: String,
}

pub(crate) struct EventBus {
    events: Mutex<VecDeque<EventEntry>>,
    logs: Mutex<VecDeque<LogEntry>>,
    /// 活动会话计数（set_session 增减，来自 MiPlay 控制通道）。
    sessions: AtomicUsize,
    /// 真正活着且已连上接收端的**输出任务**数（P13 修复：与 sessions 解耦）。
    /// sessions 只代表手机控制腿握手，输出任务断连死亡时它不会自动下降；
    /// output_alive 由输出任务自己在建立成功时 +1、收尾时 -1。
    output_alive: AtomicUsize,
    /// 最近一次输出侧向接收端成功推送帧的时刻（严格区分入站 PCM 活动）。
    last_output: Mutex<Option<Instant>>,
    /// PCM 峰值（report_peak 累计最大值）。
    pcm_peak: AtomicI32,
    /// 最近一次会话开始 / PCM 活动时刻（note_pcm_activity 刷新）。
    media_since: Mutex<Option<Instant>>,
}

impl EventBus {
    pub(crate) fn new() -> Self {
        Self {
            events: Mutex::new(VecDeque::with_capacity(MAX_EVENTS)),
            logs: Mutex::new(VecDeque::with_capacity(MAX_LOGS)),
            sessions: AtomicUsize::new(0),
            output_alive: AtomicUsize::new(0),
            last_output: Mutex::new(None),
            pcm_peak: AtomicI32::new(0),
            media_since: Mutex::new(None),
        }
    }

    pub(crate) fn sessions(&self) -> usize {
        self.sessions.load(Ordering::Relaxed)
    }

    pub(crate) fn outputs_alive(&self) -> usize {
        self.output_alive.load(Ordering::Relaxed)
    }

    pub(crate) fn last_output(&self) -> Option<Instant> {
        self.last_output.lock().ok().and_then(|g| *g)
    }

    /// 输出任务成功连上接收端：计为活着并记录时刻。
    pub(crate) fn output_up(&self) {
        self.output_alive.fetch_add(1, Ordering::Relaxed);
        *self.last_output.lock().unwrap() = Some(Instant::now());
    }

    /// 输出任务收尾（正常或断连）：从活着计数中移除。
    pub(crate) fn output_down(&self) {
        self.output_alive
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_sub(1))
            })
            .ok();
    }

    /// 控制会话全部结束后的兜底清零（P13 修复）。
    ///
    /// 输出任务是独立 spawn 的，手机切回本机走 TCP 断连路径会 `abort()` WFD handle；
    /// 若输出任务卡在 paused 空转或 teardown，OutputGuard 的 Drop 不会触发，
    /// 导致 outputAlive 永久残留、WebUI 假健康。控制会话归零时强制清零，
    /// 保证可观测性与真实推流状态一致（后续 guard 迟到 Drop 走 saturating_sub，无害）。
    pub(crate) fn reset_outputs(&self) {
        self.output_alive.store(0, Ordering::Relaxed);
        *self.last_output.lock().unwrap() = None;
    }

    /// 每次成功向接收端推送帧都刷新（与入站 PCM 活动的 note_activity 区分）。
    pub(crate) fn note_output(&self) {
        *self.last_output.lock().unwrap() = Some(Instant::now());
    }

    pub(crate) fn pcm_peak(&self) -> i32 {
        self.pcm_peak.load(Ordering::Relaxed)
    }

    pub(crate) fn media_since(&self) -> Option<Instant> {
        self.media_since.lock().ok().and_then(|g| *g)
    }

    pub(crate) fn session_up(&self) {
        self.sessions.fetch_add(1, Ordering::Relaxed);
        *self.media_since.lock().unwrap() = Some(Instant::now());
    }

    pub(crate) fn session_down(&self) {
        self.sessions
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_sub(1))
            })
            .ok();
    }

    /// 每次 PCM 块到达都刷新（media.rs 媒体循环调用），供 /api/health 的
    /// lastPcmSecondsAgo 反映「最近一次 PCM 活动」而不是「会话开始时间」。
    pub(crate) fn note_activity(&self) {
        *self.media_since.lock().unwrap() = Some(Instant::now());
    }

    pub(crate) fn report_peak(&self, peak: i32) {
        self.pcm_peak.fetch_max(peak, Ordering::Relaxed);
    }

    /// 在关键路径记录一条活动事件（同时进日志流）。
    pub(crate) fn emit(&self, level: &str, title: &str, detail: &str) {
        let title = sanitize_log_text(title);
        let detail = sanitize_log_text(detail);
        push(
            &self.events,
            MAX_EVENTS,
            EventEntry {
                time: clock(),
                level: level.to_string(),
                title: title.clone(),
                detail: detail.clone(),
            },
        );
        push(
            &self.logs,
            MAX_LOGS,
            LogEntry {
                time: clock(),
                level: level.to_uppercase(),
                module: "miaird".into(),
                message: format!("{title} — {detail}"),
            },
        );
    }

    pub(crate) fn push_log(&self, level: &str, module: &str, message: &str) {
        let message = sanitize_log_text(message);
        push(
            &self.logs,
            MAX_LOGS,
            LogEntry {
                time: clock(),
                level: level.to_uppercase(),
                module: module.to_string(),
                message,
            },
        );
    }

    pub(crate) fn events_json(&self) -> Vec<Value> {
        self.events
            .lock()
            .map(|g| {
                g.iter()
                    .map(|e| json!({"time": e.time, "level": e.level, "title": e.title, "detail": e.detail}))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn logs_json(&self) -> Vec<Value> {
        self.logs
            .lock()
            .map(|g| {
                g.iter()
                    .map(|l| json!({"time": l.time, "level": l.level, "module": l.module, "message": l.message}))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn clock() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let local = (secs + 8 * 3600) % 86_400;
    format!("{:02}:{:02}:{:02}", local / 3600, (local % 3600) / 60, local % 60)
}

fn push<T: Clone>(buffer: &Mutex<VecDeque<T>>, limit: usize, item: T) {
    if let Ok(mut guard) = buffer.lock() {
        guard.push_front(item);
        while guard.len() > limit {
            guard.pop_back();
        }
    }
}

/// 清理用户可控字符串（title/detail 等）：去掉 `\n\r\t` 之外的 C0 控制字符，
/// 防止伪造多行日志（日志注入）。保留 \n\r\t 以便合法换行正常展示。
fn sanitize_log_text(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || c == '\r' || c == '\t' || !c.is_control())
        .collect()
}
