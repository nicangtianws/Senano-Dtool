//! 业务层：任务管理、设置服务、事件定义（设计文档 3.2 节）。

pub mod events;
pub mod settings;
pub mod task_manager;

use std::sync::{Arc, Mutex};

use crate::engine::scheduler::SchedulerHandle;
use crate::engine::HttpOptions;
use crate::platform::tray::Tray;
use crate::store::db::Database;

pub use settings::{Settings, SettingsService};

/// 按设置构建 HTTP 客户端参数（代理 + User-Agent，设计文档 4.3.7）。
pub fn build_http_options(settings: &Settings) -> HttpOptions {
    HttpOptions {
        proxy: build_proxy(settings),
        user_agent: settings.user_agent.clone(),
    }
}

/// 按设置构建代理（底部开关与代理模式联动）。
pub fn build_proxy(settings: &Settings) -> Option<reqwest::Proxy> {
    if !settings.proxy_enabled {
        return None;
    }
    match settings.proxy_mode.as_str() {
        "system" => crate::platform::system_proxy::read_ie_proxy()
            .and_then(|url| reqwest::Proxy::all(url).ok()),
        "custom" => {
            let host = settings.proxy_host.trim();
            if host.is_empty() || settings.proxy_port == 0 {
                return None;
            }
            let scheme = if settings.proxy_type == "socks5" {
                "socks5h"
            } else {
                "http"
            };
            reqwest::Proxy::all(format!("{scheme}://{host}:{}", settings.proxy_port)).ok()
        }
        _ => None,
    }
}

/// UI 与引擎共享的应用状态（main 组装后传入 UI 层）。
pub struct SharedState {
    pub db: Arc<Database>,
    pub settings: SettingsService,
    pub tasks: task_manager::TaskManager,
    pub scheduler: SchedulerHandle,
    /// 引擎事件接收端（UI 事件循环消费）
    pub events_rx: smol::channel::Receiver<events::AppEvent>,
    /// 托盘命令接收端（UI 事件循环消费）
    pub tray_rx: smol::channel::Receiver<crate::platform::tray::TrayCommand>,
    /// 第二实例激活信号接收端（UI 事件循环消费）
    pub activate_rx: smol::channel::Receiver<()>,
    /// 托盘句柄（更新 tooltip 用）
    pub tray: Arc<Mutex<Option<Tray>>>,
    /// 更新检查结果（最新版本号）
    pub latest_version: Arc<Mutex<Option<String>>>,
}
