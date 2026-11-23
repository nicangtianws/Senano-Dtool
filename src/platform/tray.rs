//! 系统托盘（设计文档 4.6 节，需求 FR-47~FR-52）。

use anyhow::{Context as _, Result};
use smol::channel::Sender;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::ui::i18n::Lang;

/// 托盘命令（托盘事件线程 → UI 事件循环）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenMain,
    PauseAll,
    ResumeAll,
    Quit,
}

/// 生成托盘图标（32×32 RGBA）：蓝色方块 + 白色向下箭头。
///
/// 注意：tray-icon 的 Icon::from_rgba 在转 HICON 时把每像素 1 字节的 alpha mask
/// 传给了期望 1 位/像素的 CreateIcon，带透明像素的图标会在任务栏上渲染为
/// 黑色块（暗色任务栏上几乎不可见）。因此图标必须全不透明背景。
fn make_icon() -> Icon {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let background = [0x2f, 0x81, 0xf7, 0xff];
    let arrow = [0xff, 0xff, 0xff, 0xff];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let i = ((y * SIZE + x) * 4) as usize;
            // 向下箭头：箭杆 + 箭头 + 底部横杆
            let in_shaft = (14..=17).contains(&x) && (7..=21).contains(&y);
            let in_head = x.abs_diff(16) + y.abs_diff(22) <= 7 && y <= 22;
            let in_bar = (10..=21).contains(&x) && (24..=26).contains(&y);
            if in_shaft || in_head || in_bar {
                rgba[i..i + 4].copy_from_slice(&arrow);
            } else {
                // 全不透明背景（四角同底色，见上注释）
                rgba[i..i + 4].copy_from_slice(&background);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).expect("托盘图标数据无效")
}

/// 托盘句柄（进程生命周期内常驻）。
pub struct Tray {
    icon: TrayIcon,
}

/// 诊断：查询托盘消息窗口是否存活（调试用，`tray_icon_app` 为 tray-icon 注册的窗口类）。
#[allow(dead_code)]
fn tray_window_alive() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let name: Vec<u16> = "tray_icon_app".encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { FindWindowW(windows::core::PCWSTR(name.as_ptr()), windows::core::PCWSTR::null()) };
    match hwnd {
        Ok(h) => !h.is_invalid(),
        Err(_) => false,
    }
}

/// 诊断：用 Shell_NotifyIconGetRect 打印各 uID 图标的注册状态与屏幕位置。
/// 失败（Err）表示该 uID 图标未注册；成功则打印任务栏中的矩形。
fn diagnose_tray_icons() {
    use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let name: Vec<u16> = "tray_icon_app".encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = match unsafe {
        FindWindowW(windows::core::PCWSTR(name.as_ptr()), windows::core::PCWSTR::null())
    } {
        Ok(h) => h,
        Err(_) => {
            log::warn!("诊断失败：未找到托盘消息窗口");
            return;
        }
    };
    for uid in 1u32..=3 {
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: hwnd,
            uID: uid,
            guidItem: windows::core::GUID::zeroed(),
        };
        match unsafe { Shell_NotifyIconGetRect(&identifier) } {
            Ok(rect) => log::info!(
                "托盘诊断 uID={uid}: 已注册，屏幕位置 ({},{})-({},{})",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom
            ),
            Err(_) => log::info!("托盘诊断 uID={uid}: 未注册"),
        }
    }
}

impl Tray {
    /// 创建托盘：左击打开主界面，右键菜单四项（FR-49/FR-50）。
    pub fn create(tx: Sender<TrayCommand>, lang: Lang) -> Result<Self> {
        let menu = Menu::new();
        let open = MenuItem::with_id("open", tr_open(lang), true, None);
        let pause_all = MenuItem::with_id("pause_all", tr_pause_all(lang), true, None);
        let resume_all = MenuItem::with_id("resume_all", tr_resume_all(lang), true, None);
        let quit = MenuItem::with_id("quit", tr_quit(lang), true, None);
        menu.append(&open)?;
        menu.append(&pause_all)?;
        menu.append(&resume_all)?;
        menu.append(&quit)?;

        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let cmd = match event.id().as_ref() {
                "open" => TrayCommand::OpenMain,
                "pause_all" => TrayCommand::PauseAll,
                "resume_all" => TrayCommand::ResumeAll,
                "quit" => TrayCommand::Quit,
                _ => return,
            };
            let _ = menu_tx.send_blocking(cmd);
        }));

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx.send_blocking(TrayCommand::OpenMain);
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(make_icon())
            .with_tooltip(crate::store::db::APP_NAME)
            .build()
            .context("创建系统托盘失败")?;
        log::info!("系统托盘已创建（窗口存活: {}）", tray_window_alive());
        diagnose_tray_icons();
        Ok(Self { icon })
    }

    /// 更新悬停提示（FR-48：总下载速度，UI 1s 节流调用）。
    pub fn set_tooltip(&self, text: &str) {
        if let Err(e) = self.icon.set_tooltip(Some(text)) {
            log::debug!("更新托盘提示失败: {e}");
        }
    }
}

fn tr_open(lang: Lang) -> String {
    crate::ui::i18n::tr("tray_open_main", lang).to_string()
}
fn tr_pause_all(lang: Lang) -> String {
    crate::ui::i18n::tr("tray_pause_all", lang).to_string()
}
fn tr_resume_all(lang: Lang) -> String {
    crate::ui::i18n::tr("tray_resume_all", lang).to_string()
}
fn tr_quit(lang: Lang) -> String {
    crate::ui::i18n::tr("tray_quit", lang).to_string()
}
