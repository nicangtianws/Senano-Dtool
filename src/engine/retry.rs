//! 重试策略（设计文档 4.3.5）。
//!
//! 网络类错误单块重试 3 次，退避 1s/2s/4s；4xx 不重试直接判失败。

use std::time::Duration;

use super::MAX_RETRIES;

/// 第 `retry` 次（从 0 起）重试前的退避时长。
pub fn backoff(retry: u32) -> Duration {
    const STEPS: [u64; 3] = [1, 2, 4];
    Duration::from_secs(STEPS[retry.min(2) as usize])
}

/// 是否还有重试机会。
pub fn can_retry(retry: u32) -> bool {
    retry < MAX_RETRIES
}

/// HTTP 状态码是否可重试（5xx / 408 / 429）。
pub fn status_retryable(status: u16) -> bool {
    (500..=599).contains(&status) || status == 408 || status == 429
}
