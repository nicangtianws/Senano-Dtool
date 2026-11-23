//! UI 层：主窗口、设置窗口、弹窗与组件（设计文档 4.4 节）。

pub mod i18n;
pub mod main_window;
pub mod settings_window;
pub mod task_table;
pub mod theme;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::SharedState;
use crate::platform::tray::TrayCommand;

use main_window::MainView;

/// 隐藏锚点窗口视图：不渲染任何内容。
///
/// gpui-pre 的跨线程任务唤醒靠 PostMessageW 到第一个窗口句柄（dispatcher 在首个窗口
/// WM_NCCREATE 中创建并保存该 hwnd）。主窗口关闭销毁后，若没有其他窗口存活，
/// 后台线程发送的事件将永远无法唤醒主线程事件循环（托盘点击、激活信号、下载进度全部冻结）。
/// 因此应用启动时先创建这个不可见锚点窗口并保持其存活。
struct AnchorView {}

impl Render for AnchorView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 主窗口默认尺寸与最小尺寸。
/// 最小宽度 960px：保证顶部工具栏与任务表格 9 列（合计约 938px）完整显示。
pub fn main_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1000.0), px(640.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(960.0), px(480.0))),
        ..Default::default()
    }
}

/// 设置窗口默认尺寸与最小尺寸。
pub fn settings_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(560.0), px(640.0)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(520.0), px(480.0))),
        ..Default::default()
    }
}

/// 启动 UI：创建主视图、事件循环与主窗口，进入事件循环（阻塞直到退出）。
pub fn run(shared: SharedState, minimized: bool) {
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        // Windows 应用身份（AUMID）：系统通知（toast）的前置条件
        cx.set_app_identity("senano.dltool.app", crate::store::db::APP_NAME);
        // gpui-component 主题（DataTable 等组件取色来源）与应用调色板对齐
        {
            let theme_name = shared.settings.get().theme;
            let palette = theme::resolve(&theme_name);
            theme::apply_component_theme(cx, &theme_name, &palette);
        }

        // 1. 先创建隐藏锚点窗口（唤醒锚点，必须先于主窗口创建，见 AnchorView 注释）
        {
            let anchor_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1.0), px(1.0)),
                    cx,
                ))),
                show: false,
                focus: false,
                ..Default::default()
            };
            let anchor = cx.open_window(anchor_options, |_, cx| {
                cx.new(|_| AnchorView {})
            });
            if let Err(e) = anchor {
                log::error!("创建唤醒锚点窗口失败: {e}");
            } else {
                log::info!("唤醒锚点窗口已创建");
            }
        }

        // 主视图（窗口关闭后实体保留，托盘可重新打开）
        let main_view = cx.new(|cx| MainView::new(cx, &shared));

        // 窗口关闭转发给主视图（清空句柄，供托盘重开）
        let mv = main_view.clone();
        cx.on_window_closed(move |cx, id| {
            mv.update(cx, |view, cx| view.on_window_closed(id, cx));
        })
        .detach();

        // 关窗通知按钮回调：打开主窗口 / 退出应用
        {
            let mv = main_view.clone();
            let scheduler = shared.scheduler.clone();
            cx.on_system_notification_response(move |response, cx| {
                if response.tag == "minimized-to-tray" {
                    match response.action_id.as_deref() {
                        Some("open") => MainView::ensure_window(cx, &mv),
                        Some("quit") => scheduler.shutdown(),
                        _ => {}
                    }
                }
            });
        }

        // 引擎事件循环
        {
            let mv = main_view.clone();
            let rx = shared.events_rx.clone();
            cx.spawn(async move |cx| {
                while let Ok(event) = rx.recv().await {
                    let mv = mv.clone();
                    let _ = cx.update(|cx| {
                        mv.update(cx, |view, cx| view.on_event(event, cx));
                    });
                }
            })
            .detach();
        }

        // 托盘命令循环
        {
            let mv = main_view.clone();
            let rx = shared.tray_rx.clone();
            let tasks = shared.tasks.clone();
            let scheduler = shared.scheduler.clone();
            cx.spawn(async move |cx| {
                while let Ok(cmd) = rx.recv().await {
                    let mv = mv.clone();
                    let tasks = tasks.clone();
                    let scheduler = scheduler.clone();
                    let _ = cx.update(move |cx| match cmd {
                        TrayCommand::OpenMain => {
                            MainView::ensure_window(cx, &mv);
                        }
                        TrayCommand::PauseAll => {
                            tasks.pause_all();
                        }
                        TrayCommand::ResumeAll => {
                            tasks.resume_all();
                        }
                        TrayCommand::Quit => {
                            // 退出流程：暂停所有任务并落盘，完成后引擎发 ShutdownComplete 再退出
                            scheduler.shutdown();
                        }
                    });
                }
            })
            .detach();
        }

        // 第二实例激活信号循环
        {
            let mv = main_view.clone();
            let rx = shared.activate_rx.clone();
            cx.spawn(async move |cx| {
                while let Ok(()) = rx.recv().await {
                    log::info!("收到激活信号，重新打开主窗口");
                    let mv = mv.clone();
                    let _ = cx.update(|cx| {
                        MainView::ensure_window(cx, &mv);
                    });
                }
            })
            .detach();
        }

        // 打开主窗口（--minimized 自启时仅驻留托盘，设计文档 5.1 步骤 7）
        if !minimized {
            MainView::ensure_window(cx, &main_view);
        }
        cx.activate(true);
    });
}
