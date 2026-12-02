//! 轻量级下载器入口。
//!
//! 启动流程见设计文档 5.1 节：
//! 单实例互斥 → 初始化数据目录/数据库 → 加载设置 → 启动引擎/托盘 → 进入 UI 主循环。

// release 为 GUI 子系统（不弹控制台）；debug 保留控制台便于查看日志。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Write;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use senano_dtool::app::{SettingsService, SharedState};
use senano_dtool::{app, engine, platform, store, ui};

/// 单实例互斥体名称（Windows 命名互斥体，设计文档 5.1 节）。
const SINGLE_INSTANCE_MUTEX: &str = "senano-dltool.single-instance";
/// 第二实例激活事件名称（设计文档 4.8 节）。
const ACTIVATION_EVENT: &str = "senano-dltool.activation";

/// 初始化日志。
///
/// - debug：输出到控制台（info）。
/// - release：GUI 子系统无控制台，默认 warn 并追加到 `%APPDATA%/<应用名>/app.log`；
///   超过 2 MB 时轮转为 `app.log.1`（只保留一份旧日志）。
fn init_logging() {
    let default_filter = if cfg!(debug_assertions) { "info" } else { "warn" };
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter));
    builder.format(|buf, record| {
        if record.target().is_empty() {
            return Ok(());
        }
        writeln!(
            buf,
            "[{} {} {}] {}",
            buf.timestamp(),
            record.level(),
            record.target(),
            record.args()
        )
    });

    if !cfg!(debug_assertions) {
        if let Ok(dir) = store::db::data_dir() {
            let path = dir.join("app.log");
            let too_large = std::fs::metadata(&path)
                .map(|m| m.len() > 2 * 1024 * 1024)
                .unwrap_or(false);
            if too_large {
                let _ = std::fs::rename(&path, dir.join("app.log.1"));
            }
            if let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                builder.target(env_logger::Target::Pipe(Box::new(file)));
            }
        }
    }

    builder.init();
}

fn main() -> Result<()> {
    // 日志：开发期 info，release 默认 warn（设计文档 4.8 节）。
    init_logging();

    // 0. 内部重启模式：先等旧进程退出，再接管单实例锁（见 restart_for_release）。
    if let Some(pid) = relaunch_after_pid() {
        log::info!("后台替代实例启动，等待旧进程 PID={pid} 退出");
        wait_for_process_exit(pid);
        log::info!("旧进程已退出，替代实例接管");
    }

    // 1. 单实例检查：已有实例运行时触发激活事件并退出（设计文档 4.8）
    let _instance_guard = match platform::SingleInstance::acquire(SINGLE_INSTANCE_MUTEX)? {
        Some(guard) => guard,
        None => {
            platform::single_instance::signal_activation(ACTIVATION_EVENT);
            log::info!("检测到已有实例在运行，已发送激活信号，本进程退出");
            return Ok(());
        }
    };

    // 2. 初始化数据目录与数据库（含 schema 迁移，设计文档 4.2 节）
    let db = Arc::new(store::db::open_default()?);
    log::info!("数据库初始化完成: {}", store::db::data_dir()?.display());

    // 2.5 确保桌面快捷方式存在（关窗驻留后台时，双击快捷方式可找回主窗口）。
    //     放到后台线程，避免首次启动同步拉起 PowerShell 拖慢 NFR-01。
    std::thread::Builder::new()
        .name("desktop-shortcut".into())
        .spawn(platform::ensure_desktop_shortcut)
        .ok();

    // 3. 启动时加载全局设置（默认值见设计文档 4.5 节）
    let settings_service = SettingsService::new(db.clone())?;
    log::info!("设置加载完成: {:?}", settings_service.get());

    // 4. 启动下载引擎调度线程（设计文档 5.1 步骤 4）
    let (events_tx, events_rx) = smol::channel::unbounded();
    let http_provider: Arc<engine::HttpOptionsProvider> = {
        let settings = settings_service.settings.clone();
        Arc::new(move || app::build_http_options(&settings.read().unwrap()))
    };
    let (scheduler, scheduler_thread) =
        engine::Scheduler::spawn(db.clone(), http_provider.clone(), events_tx);

    // 5. 任务管理（业务层粘合）
    let tasks = app::task_manager::TaskManager::new(
        db.clone(),
        scheduler.clone(),
        settings_service.settings.clone(),
        http_provider,
    );

    // 6. 系统托盘（设计文档 5.1 步骤 5；语言取当前设置）
    let (tray_tx, tray_rx) = smol::channel::unbounded();
    let lang = ui::i18n::Lang::resolve(&settings_service.get().language);
    let tray = Arc::new(Mutex::new(Some(platform::tray::Tray::create(tray_tx, lang)?)));

    // 7. 第二实例激活信号监听
    let (activate_tx, activate_rx) = smol::channel::unbounded();
    let _activation_guard = platform::single_instance::activation_listener(ACTIVATION_EVENT, activate_tx)?;

    // 8. 更新检查（后台线程，check_update 开启时执行）
    let latest_version = Arc::new(Mutex::new(None));
    if settings_service.get().check_update {
        let latest = latest_version.clone();
        let current = platform::app_version().to_string();
        std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                if let Some(v) = platform::update::check_latest(&current) {
                    *latest.lock().unwrap() = Some(v);
                }
            })
            .ok();
    }

    // 9. 组装共享状态并进入 UI 主循环（阻塞直到退出）
    let shared = SharedState {
        db,
        settings: settings_service,
        tasks,
        scheduler,
        events_rx,
        tray_rx,
        activate_rx,
        tray,
        latest_version,
    };
    let minimized = std::env::args().any(|arg| arg == platform::autostart::MINIMIZED_ARG);
    ui::run(shared, minimized);

    // 10. UI 退出后回收调度线程（Shutdown 后线程会退出主循环，join 应快速返回）
    log::info!("UI 主循环已退出，回收调度线程");
    let _ = scheduler_thread.join();
    log::info!("应用已退出");
    // 硬退出：跳过可能阻塞的析构清理（DirectX 设备/托盘/COM），
    // 数据已由 SQLite WAL 保证持久性。避免窗口残留与进程彊死。
    std::process::exit(0);
}

/// 内部重启模式：等待旧进程退出后再接管单实例互斥体。
///
/// 用于“后台静默释放”：旧进程先拉起本进程，再退出；本进程等旧 PID 消失后
/// 继续正常启动（带 `--minimized`），从而由 OS 回收旧进程的全部 GPU/堆内存。
#[cfg(target_os = "windows")]
fn wait_for_process_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, 30_000);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_process_exit(_pid: u32) {}

fn relaunch_after_pid() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--relaunch-after" {
            return args.next().and_then(|s| s.parse::<u32>().ok());
        }
    }
    None
}
