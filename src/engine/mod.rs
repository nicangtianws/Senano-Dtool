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

/// HTTP 客户端参数：代理与自定义 User-Agent（由业务层按当前设置注入）。
#[derive(Clone, Default)]
pub struct HttpOptions {
    pub proxy: Option<reqwest::Proxy>,
    /// 自定义 User-Agent；为空表示使用默认值（应用名/版本）
    pub user_agent: String,
}

impl HttpOptions {
    /// 实际发送的 User-Agent（未配置时回退到默认值）。
    pub fn resolved_user_agent(&self) -> String {
        let ua = self.user_agent.trim();
        if ua.is_empty() {
            format!("{}/{}", crate::store::db::APP_NAME, env!("CARGO_PKG_VERSION"))
        } else {
            ua.to_string()
        }
    }
}

/// HTTP 参数提供者：每次执行时读取最新设置（运行中修改代理/UA 立即生效）。
pub type HttpOptionsProvider = dyn Fn() -> HttpOptions + Send + Sync;
