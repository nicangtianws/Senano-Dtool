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

/// 主窗口默认尺寸与最小尺寸。
/// 最小宽度 960px：保证顶部工具栏与表格固定列（勾选/序号/大小/状态/速度/耗时/日期）完整显示；
/// 文件名列按剩余宽度自适应，窗口拉宽时表格铺满、文件名完整显示。
pub fn main_window_options(cx: &App, background: bool) -> WindowOptions {
    // 后台常驻（--minimized 启动 / 30 分钟定时释放后重启）时用极小窗口，
    // 让 gpui 的 8 张渲染纹理按小尺寸分配，后台 GPU 占用可忽略；
    // 用户真正打开时再恢复为 1000×640。
    // 小窗口沿用常规窗口的左上角，这样放大后（SWP_NOMOVE）正好居中。
    let normal = Bounds::centered(None, size(px(1000.0), px(640.0)), cx);
    let bounds = Bounds {
        origin: normal.origin,
        size: if background {
            size(px(200.0), px(200.0))
        } else {
            normal.size
        },
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(if background {
            // 后台窗口必须允许小到 1×1；gpui 不支持运行中修改 min_size，
            // 用户从后台打开后仍可手动拉小（布局本身按 960 宽设计）。
            size(px(1.0), px(1.0))
        } else {
            size(px(960.0), px(480.0))
        }),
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

        // 1. 主视图（主窗口关闭 = 隐藏复用，实体与窗口都常驻；托盘可重新显示）
        //
        // 说明：此前这里会先创建一个 1×1 的隐藏"唤醒锚点"窗口，用于在主窗口销毁后
        // 继续为 gpui dispatcher 提供 HWND。改为"关闭即隐藏"后主窗口始终存活，
        // 锚点不再需要；同时避免锚点因 show:false 拿不到初始尺寸、被 Windows 按
        // CW_USEDEFAULT（约屏幕 75%）创建并分配整套 D3D 纹理的问题。
        let main_view = cx.new(|cx| MainView::new(cx, &shared));

        // 窗口关闭转发给主视图（真正销毁时清空句柄；关闭到托盘走隐藏，不触发这里）
        let mv = main_view.clone();
        cx.on_window_closed(move |cx, id| {
            mv.update(cx, |view, cx| view.on_window_closed(id, cx));
        })
        .detach();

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

        // 2. 创建主窗口。--minimized 自启时创建后立即隐藏，仅驻留托盘
        //    （仍需要主窗口 HWND 作为 gpui dispatcher 的唤醒句柄，因此不能完全不建）。
        MainView::ensure_window_opts(cx, &main_view, minimized);
        if minimized {
            MainView::hide_window(cx, &main_view);
            log::info!("--minimized：主窗口已创建并隐藏，驻留托盘");
        } else {
            cx.activate(true);
        }
    });
}
