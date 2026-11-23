//! 下载引擎（设计文档 4.3 节）。

pub mod downloader;
pub mod retry;
pub mod scheduler;
pub mod speed_meter;

pub use scheduler::{Scheduler, SchedulerHandle};

use std::time::Duration;

/// 同时进行的下载任务数上限（设计文档 4.3.2）。
pub const MAX_CONCURRENT_TASKS: usize = 2;

/// UI 事件推送间隔（500ms，NFR-05）。
pub const UI_TICK: Duration = Duration::from_millis(500);

/// 进度写库间隔（≥1s，NFR-07）。
pub const DB_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// 分块读取缓冲大小（设计文档 4.3.3）。
pub const CHUNK_BUFFER_SIZE: usize = 64 * 1024;

/// 每块最大重试次数（设计文档 4.3.5）。
pub const MAX_RETRIES: u32 = 3;

/// 代理提供者：由业务层注入（平台层系统代理读取在业务层完成）。
pub type ProxyProvider = dyn Fn() -> Option<reqwest::Proxy> + Send + Sync;
