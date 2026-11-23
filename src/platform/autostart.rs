//! 开机自启（设计文档 4.7 节，需求 FR-39）。
//!
//! 通过 `auto-launch` 写 Windows 注册表 Run 键；
//! 自启时携带 `--minimized` 参数，启动后仅驻留托盘（设计文档 5.1 步骤 7）。

use anyhow::{Context as _, Result};
use auto_launch::AutoLaunchBuilder;

/// 最小化启动参数（与 main.rs 约定）。
pub const MINIMIZED_ARG: &str = "--minimized";

fn build() -> Result<auto_launch::AutoLaunch> {
    let exe = std::env::current_exe().context("获取当前程序路径失败")?;
    AutoLaunchBuilder::new()
        .set_app_name(crate::store::db::APP_NAME)
        .set_app_path(&exe.display().to_string())
        .set_args(&[MINIMIZED_ARG])
        .build()
        .context("构建开机自启配置失败")
}

/// 当前是否已启用开机自启。
pub fn is_enabled() -> bool {
    build()
        .and_then(|auto| auto.is_enabled().map_err(Into::into))
        .unwrap_or(false)
}

/// 启用/关闭开机自启；失败返回错误供 UI 提示并回滚（FR-39）。
pub fn set_enabled(enable: bool) -> Result<()> {
    let auto = build()?;
    if enable {
        auto.enable().context("写入开机自启失败")
    } else {
        auto.disable().context("移除开机自启失败")
    }
}
