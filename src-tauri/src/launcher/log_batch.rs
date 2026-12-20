//! 游戏终端日志的有界批量转发。
//!
//! Minecraft 的控制台输出可能在一瞬间爆出大量行；逐行 `emit` 会带来大量 IPC。
//! 本模块把读取线程已经脱敏过的游戏行放入有界队列，再由独立发布线程按固定间隔
//! 合并发送为 `mc-session-log-batch`：
//! - 发送节奏由 [`GAME_LOG_BATCH_INTERVAL`] 限制（默认 10 次/秒，要求 8–12 次/秒）；
//! - 队列同时受行数与字节数限制，溢出时丢弃最旧的行并累计 `dropped`（保留最新）；
//! - 单行超过 [`GAME_LOG_LINE_MAX_BYTES`] 时在 UTF-8 字符边界截断并追加省略标记；
//! - 首条稀疏日志不会被刻意等到下一个间隔；`close` 会立即冲刷剩余队列。
//!
//! 系统日志（`kind = "system"`）不走这里，仍由启动器逐条发送 `mc-session-log`。

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::Serialize;

/// 游戏日志批量间隔（默认 100 ms，即最多 10 批/秒，处于 8–12 次/秒范围内）。
pub const GAME_LOG_BATCH_INTERVAL: Duration = Duration::from_millis(100);
/// 队列最多保留的游戏日志行数；溢出时从最旧的行开始丢弃。
pub const GAME_LOG_QUEUE_MAX_LINES: usize = 2048;
/// 队列最多保留的游戏日志字节数（按每行 `len()` 累加）；溢出时丢弃最旧的行。
pub const GAME_LOG_QUEUE_MAX_BYTES: usize = 256 * 1024;
/// 单条展示行最多保留的字节数（截断后含省略标记）。
pub const GAME_LOG_LINE_MAX_BYTES: usize = 4096;
const TRUNCATED_SUFFIX: &str = "…[已截断]";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionLogBatchPayload {
    pub session_id: u64,
    /// 本批包含的游戏日志行（已脱敏，可能含 ANSI 转义）。
    pub lines: Vec<String>,
    /// 自上一批以来因队列溢出被丢弃的最旧行数。
    pub dropped: u64,
}

#[derive(Default)]
struct QueueState {
    lines: VecDeque<String>,
    bytes: usize,
    dropped: u64,
    closed: bool,
}

pub(crate) struct GameLogQueue {
    state: Mutex<QueueState>,
    wake: Condvar,
    interval: Duration,
    max_lines: usize,
    max_bytes: usize,
    max_line_bytes: usize,
}

impl GameLogQueue {
    fn new() -> Self {
        Self::with_config(
            GAME_LOG_BATCH_INTERVAL,
            GAME_LOG_QUEUE_MAX_LINES,
            GAME_LOG_QUEUE_MAX_BYTES,
            GAME_LOG_LINE_MAX_BYTES,
        )
    }

    fn with_config(
        interval: Duration,
        max_lines: usize,
        max_bytes: usize,
        max_line_bytes: usize,
    ) -> Self {
        Self {
            state: Mutex::new(QueueState::default()),
            wake: Condvar::new(),
            interval,
            max_lines,
            max_bytes,
            max_line_bytes,
        }
    }

    /// 入队一行已脱敏的游戏日志。`close` 之后的新行会被忽略。
    pub(crate) fn push(&self, line: String) {
        let line = cap_display_line(line, self.max_line_bytes);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return;
        }
        // 队列超限时丢弃最旧的行，保留最新输出；被丢弃的行数随下一批一并上报。
        while state.lines.len() >= self.max_lines
            || state.bytes.saturating_add(line.len()) > self.max_bytes
        {
            let Some(removed) = state.lines.pop_front() else {
                // 队列已空仍放不下这一行（极端配置）：丢弃该行并计数，保持有界。
                state.dropped = state.dropped.saturating_add(1);
                return;
            };
            state.bytes = state.bytes.saturating_sub(removed.len());
            state.dropped = state.dropped.saturating_add(1);
        }
        let was_empty = state.lines.is_empty();
        state.bytes = state.bytes.saturating_add(line.len());
        state.lines.push_back(line);
        // 只在从空变为非空时唤醒：限速等待期间无需被每一次入队打断。
        if was_empty {
            self.wake.notify_one();
        }
    }

    /// 请求结束：发布线程会立即冲刷剩余队列并退出。
    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        self.wake.notify_all();
    }
}

/// 超过上限时在 UTF-8 字符边界截断，并保证结果不超过 `max_bytes`。
fn cap_display_line(line: String, max_bytes: usize) -> String {
    if line.len() <= max_bytes {
        return line;
    }
    let suffix = if max_bytes > TRUNCATED_SUFFIX.len() {
        TRUNCATED_SUFFIX
    } else {
        ""
    };
    let mut end = max_bytes - suffix.len();
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + suffix.len());
    out.push_str(&line[..end]);
    out.push_str(suffix);
    out
}

fn run_publisher<F>(queue: Arc<GameLogQueue>, session_id: u64, mut emit: F)
where
    F: FnMut(SessionLogBatchPayload),
{
    let mut last_emit: Option<Instant> = None;
    loop {
        let (payload, closed) = {
            let mut state = queue.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.closed {
                    // 退出前立即冲刷剩余行与 dropped，不再等待限速间隔。
                    break;
                }
                if !state.lines.is_empty() {
                    match last_emit {
                        // 首条稀疏日志无需等待间隔，直接发送。
                        None => break,
                        Some(last) => {
                            let elapsed = last.elapsed();
                            if elapsed >= queue.interval {
                                break;
                            }
                            let wait = queue.interval - elapsed;
                            let (guard, _) = queue
                                .wake
                                .wait_timeout(state, wait)
                                .unwrap_or_else(|e| e.into_inner());
                            state = guard;
                            continue;
                        }
                    }
                }
                state = queue.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            let lines = state.lines.drain(..).collect::<Vec<_>>();
            state.bytes = 0;
            let dropped = std::mem::take(&mut state.dropped);
            let closed = state.closed;
            (
                SessionLogBatchPayload {
                    session_id,
                    lines,
                    dropped,
                },
                closed,
            )
        };

        if !payload.lines.is_empty() || payload.dropped > 0 {
            emit(payload);
            last_emit = Some(Instant::now());
        }
        if closed {
            break;
        }
    }
}

/// 游戏日志批量发布器：持有发布线程与共享队列。
///
/// PTY 读取线程通过 [`GameLogPublisher::queue`] 拿到入队端；主流程在发送
/// `mc-session-state` 的退出事件前调用 [`GameLogPublisher::finish`]。
pub(crate) struct GameLogPublisher {
    queue: Arc<GameLogQueue>,
    handle: Option<JoinHandle<()>>,
}

impl GameLogPublisher {
    pub(crate) fn start<F>(session_id: u64, emit: F) -> Self
    where
        F: FnMut(SessionLogBatchPayload) + Send + 'static,
    {
        let queue = Arc::new(GameLogQueue::new());
        let thread_queue = Arc::clone(&queue);
        let handle = match thread::Builder::new()
            .name(format!("mc-log-batcher-{}", session_id))
            .spawn(move || run_publisher(thread_queue, session_id, emit))
        {
            Ok(handle) => Some(handle),
            Err(e) => {
                tracing::warn!(
                    session_id = session_id,
                    "启动游戏日志批量转发线程失败: {}",
                    e
                );
                None
            }
        };
        Self { queue, handle }
    }

    /// 供 PTY 读取线程持有并入队的分发端。
    pub(crate) fn queue(&self) -> Arc<GameLogQueue> {
        Arc::clone(&self.queue)
    }

    /// 停止接收新行、立即冲刷最后一批并等待发布线程退出。
    ///
    /// 不依赖 PTY 读取线程是否已经退出，因此读取线程卡在 `read` 时也不会阻塞。
    pub(crate) fn finish(&mut self) {
        self.queue.close();
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                tracing::warn!("游戏日志批量转发线程异常退出");
            }
        }
    }
}

impl Drop for GameLogPublisher {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cap_display_line, run_publisher, GameLogPublisher, GameLogQueue, SessionLogBatchPayload,
        GAME_LOG_BATCH_INTERVAL, TRUNCATED_SUFFIX,
    };
    use std::{
        sync::{mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn batch_payload_uses_expected_camel_case_shape() {
        let payload = SessionLogBatchPayload {
            session_id: 41,
            lines: vec!["hello".to_string()],
            dropped: 3,
        };
        let json = serde_json::to_value(&payload).expect("序列化批量日志载荷");
        assert_eq!(
            json,
            serde_json::json!({
                "sessionId": 41,
                "lines": ["hello"],
                "dropped": 3
            })
        );
    }

    #[test]
    fn configured_batch_rate_is_within_8_to_12_per_second() {
        let per_second = 1.0 / GAME_LOG_BATCH_INTERVAL.as_secs_f64();
        assert!(
            (8.0..=12.0).contains(&per_second),
            "批量频率 {per_second}/s 不在 8–12/s 范围内"
        );
    }

    #[test]
    fn queue_overflow_keeps_latest_lines_and_counts_dropped() {
        let queue = GameLogQueue::with_config(Duration::from_secs(60), 4, 1024, 64);
        for i in 1..=6 {
            queue.push(format!("line-{i}"));
        }
        let state = queue.state.lock().unwrap();
        let lines: Vec<&str> = state.lines.iter().map(String::as_str).collect();
        assert_eq!(lines, ["line-3", "line-4", "line-5", "line-6"]);
        assert_eq!(state.dropped, 2);
        assert_eq!(
            state.bytes,
            state.lines.iter().map(String::len).sum::<usize>()
        );
    }

    #[test]
    fn queue_overflow_respects_byte_budget() {
        let queue = GameLogQueue::with_config(Duration::from_secs(60), 100, 12, 64);
        for i in 1..=4 {
            queue.push(format!("l{i:03}"));
        }
        let state = queue.state.lock().unwrap();
        let lines: Vec<&str> = state.lines.iter().map(String::as_str).collect();
        assert_eq!(lines, ["l002", "l003", "l004"]);
        assert_eq!(state.bytes, 12);
        assert_eq!(state.dropped, 1);
    }

    #[test]
    fn display_line_is_capped_on_utf8_boundary() {
        let long = format!("{}{}", "日".repeat(100), "tail");
        let capped = cap_display_line(long.clone(), 32);
        assert!(capped.len() <= 32);
        assert!(capped.ends_with(TRUNCATED_SUFFIX));
        assert!(capped.starts_with('日'));
        assert!(std::str::from_utf8(capped.as_bytes()).is_ok());
        assert_ne!(capped.len(), long.len());
        assert_eq!(cap_display_line("短行".to_string(), 32), "短行");
    }

    #[test]
    fn queue_applies_display_line_cap() {
        let queue = GameLogQueue::with_config(Duration::from_secs(60), 8, 1024, 32);
        queue.push("x".repeat(200));
        let state = queue.state.lock().unwrap();
        let line = state.lines.front().expect("应有一行入队");
        assert!(line.len() <= 32);
        assert!(line.ends_with(TRUNCATED_SUFFIX));
    }

    #[test]
    fn first_sparse_line_is_not_held_for_full_interval() {
        let interval = Duration::from_secs(2);
        let queue = Arc::new(GameLogQueue::with_config(interval, 8, 1024, 64));
        let (tx, rx) = mpsc::channel();
        let worker_queue = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            run_publisher(worker_queue, 7, move |payload| {
                let _ = tx.send(payload);
            });
        });
        let started = Instant::now();
        queue.push("first".to_string());
        let payload = rx
            .recv_timeout(Duration::from_millis(800))
            .expect("首条日志不应等待完整的 2s 间隔");
        assert_eq!(payload.session_id, 7);
        assert_eq!(payload.lines, ["first"]);
        assert_eq!(payload.dropped, 0);
        assert!(started.elapsed() < Duration::from_millis(800));

        // 第二批必须至少等满一个间隔；关闭时立即冲刷剩余行
        queue.push("second".to_string());
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "不应在间隔之前发送第二批"
        );
        queue.close();
        let final_payload = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("关闭时应立即冲刷最后一批");
        assert_eq!(final_payload.lines, ["second"]);
        handle.join().unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn dropped_count_is_reported_with_latest_lines_and_close_flushes_immediately() {
        let queue = Arc::new(GameLogQueue::with_config(
            Duration::from_secs(60),
            4,
            1024,
            64,
        ));
        let (tx, rx) = mpsc::channel();
        let worker_queue = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            run_publisher(worker_queue, 12, move |payload| {
                let _ = tx.send(payload);
            });
        });
        queue.push("first".to_string());
        let first = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("第一批应立即到达");
        assert_eq!(first.lines, ["first"]);
        assert_eq!(first.dropped, 0);

        // 队列上限 4 行：推入 6 行后应保留最新 4 行并丢弃最旧 2 行
        for i in 1..=6 {
            queue.push(format!("l{i}"));
        }
        queue.close();
        // close 之后的新行必须被忽略，不能再出现在事件中
        queue.push("after-close".to_string());
        let final_payload = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("关闭应立即冲刷未满一个间隔的剩余行");
        assert_eq!(final_payload.lines, ["l3", "l4", "l5", "l6"]);
        assert_eq!(final_payload.dropped, 2);
        handle.join().unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn consecutive_batches_respect_the_interval_and_coalesce_bursts() {
        let interval = Duration::from_millis(150);
        let queue = Arc::new(GameLogQueue::with_config(interval, 1024, 64 * 1024, 128));
        let (tx, rx) = mpsc::channel();
        let worker_queue = Arc::clone(&queue);
        let handle = thread::spawn(move || {
            run_publisher(worker_queue, 3, move |payload| {
                let _ = tx.send((Instant::now(), payload));
            });
        });
        queue.push("l0".to_string());
        let (first_at, first) = rx
            .recv_timeout(Duration::from_millis(2000))
            .expect("第一批应立即到达");
        assert_eq!(first.lines, ["l0"]);

        for i in 1..=5 {
            queue.push(format!("l{i}"));
        }
        let (second_at, second) = rx
            .recv_timeout(Duration::from_millis(2000))
            .expect("第二批应在间隔后到达");
        let spacing = second_at.duration_since(first_at);
        assert!(
            spacing + Duration::from_millis(5) >= interval,
            "两批间隔过短: {spacing:?}"
        );
        assert_eq!(second.lines, ["l1", "l2", "l3", "l4", "l5"]);
        assert_eq!(second.dropped, 0);
        queue.close();
        handle.join().unwrap();
    }

    #[test]
    fn publisher_finish_flushes_and_joins_without_reader() {
        let (tx, rx) = mpsc::channel();
        let mut publisher = GameLogPublisher::start(21, move |payload| {
            let _ = tx.send(payload);
        });
        let queue = publisher.queue();
        queue.push("queued".to_string());
        // 模拟读取线程在 finish 后仍卡住、甚至尝试继续入队
        publisher.finish();
        queue.push("late".to_string());
        let payload = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("finish 应冲刷剩余行");
        assert_eq!(payload.session_id, 21);
        assert_eq!(payload.lines, ["queued"]);
        // finish 已 join 发布线程：不应再有任何事件
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        // Drop 再次调用 finish 必须幂等
        drop(publisher);
    }
}
