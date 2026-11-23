//! 速度统计：5 秒滑动窗口（设计文档 4.3.6）。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// 最近 5s 滑动窗口的字节采样。
pub struct SpeedMeter {
    samples: VecDeque<(Instant, u64)>,
    window: Duration,
}

impl SpeedMeter {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            window: Duration::from_secs(5),
        }
    }

    /// 记录一次采样，返回窗口内平均速度（B/s）。
    pub fn sample(&mut self, now: Instant, total_bytes: u64) -> u64 {
        self.samples.push_back((now, total_bytes));
        while let Some((t, _)) = self.samples.front() {
            if now.duration_since(*t) > self.window {
                self.samples.pop_front();
            } else {
                break;
            }
        }
        let (first_t, first_b) = match self.samples.front() {
            Some(v) => *v,
            None => return 0,
        };
        let last_b = self.samples.back().map(|(_, b)| *b).unwrap_or(first_b);
        let dt = now.duration_since(first_t).as_secs_f64();
        if dt <= 0.0 || last_b < first_b {
            return 0;
        }
        ((last_b - first_b) as f64 / dt) as u64
    }
}
