//! 平台层：托盘、开机自启、更新检查、系统代理读取（设计文档 3.2 节）。

pub mod autostart;
pub mod single_instance;
pub mod system_proxy;
pub mod tray;
pub mod update;

pub use single_instance::SingleInstance;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::store::db::APP_NAME;

/// 当前本地时间字符串，如 `2026-11-20 09:30:15`（任务创建/完成时间）。
pub fn now_local_string() -> String {
    unsafe {
        let time = GetLocalTime();
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        )
    }
}

/// 系统是否为浅色主题（读取 Windows 个性化设置，默认浅色）。
pub fn system_is_light() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
    ) else {
        return true;
    };
    let value: u32 = key.get_value("AppsUseLightTheme").unwrap_or(1);
    value != 0
}

/// 系统语言是否为中文（GetUserDefaultUILanguage 主语言 ID == 0x04）。
pub fn system_language_is_zh() -> bool {
    let lang = unsafe { GetUserDefaultUILanguage() };
    (lang & 0xFF) == 0x04
}

/// 在文件管理器打开目录（若传入文件则打开其所在目录，FR-24）。
///
/// 注意：不能用 `/select,path` 组合参数——Windows 对含空格的参数自动加引号后，
/// explorer 无法解析带引号的 /select 组合参数，会静默打开默认「文档」文件夹。
pub fn reveal_in_explorer(path: &Path) -> Result<()> {
    let dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| path.to_path_buf())
    };
    Command::new("explorer")
        .arg(&dir)
        .spawn()
        .context("打开文件管理器失败")?;
    Ok(())
}

/// 用系统默认程序打开文件（FR-24 文件名点击）。
pub fn open_path(path: &Path) -> Result<()> {
    Command::new("cmd")
        .args(["/C", "start", "", &path.display().to_string()])
        .spawn()
        .context("打开文件失败")?;
    Ok(())
}

/// 关于页图标：把内嵌的 256×256 PNG 落到数据目录并返回绝对路径。
///
/// 直接 `img("assets/...")` 依赖进程工作目录，安装后会失效；
/// 这里按需把资源写出一份到 `%APPDATA%/<应用名>/app-icon.png`。
pub fn app_icon_path() -> PathBuf {
    static ICON_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ICON_PATH
        .get_or_init(|| {
            const ICON_PNG: &[u8] = include_bytes!("../../assets/app-icon.png");
            let path = match crate::store::db::data_dir() {
                Ok(dir) => dir.join("app-icon.png"),
                Err(_) => std::env::temp_dir().join("senano-dtool-app-icon.png"),
            };
            let stale = std::fs::metadata(&path)
                .map(|m| m.len() as usize != ICON_PNG.len())
                .unwrap_or(true);
            if stale {
                if let Err(e) = std::fs::write(&path, ICON_PNG) {
                    log::warn!("写入关于页图标失败 {}: {e}", path.display());
                }
            }
            path
        })
        .clone()
}

/// 打开主页（关于页链接）。
pub fn open_url(url: &str) -> Result<()> {
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .context("打开链接失败")?;
    Ok(())
}

/// 确保桌面快捷方式存在（不存在时创建）。
///
/// 主窗口关闭后应用驻留托盘；任务栏不可见（全屏/自动隐藏）时，
/// 双击桌面快捷方式可通过单实例激活信号重新打开主窗口。
pub fn ensure_desktop_shortcut() {
    let Some(desktop) = dirs::desktop_dir() else {
        return;
    };
    let shortcut = desktop.join(format!("{}.lnk", APP_NAME));
    if shortcut.exists() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.Save()",
        shortcut.display(),
        exe.display()
    );
    match Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .status()
    {
        Ok(status) if status.success() => log::info!("已创建桌面快捷方式: {}", shortcut.display()),
        _ => log::warn!("创建桌面快捷方式失败: {}", shortcut.display()),
    }
}

/// 应用版本号。
pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// 应用显示名。
pub fn app_display_name() -> &'static str {
    APP_NAME
}
