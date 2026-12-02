//! 主窗口：顶部功能栏 / 任务列表 / 详情面板 / 底部功能栏（需求 3.1 节）。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use anyhow::Result;
use gpui_kit::base::input::{Input, InputState};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Size, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::events::{AppEvent, TaskProgress};
use crate::app::settings::SettingsService;
use crate::app::task_manager::TaskManager;
use crate::engine::downloader::ProbeResult;
use crate::engine::scheduler::SchedulerHandle;
use crate::platform::tray::Tray;
use crate::store::db::TaskRecord;
use crate::store::db::TaskSort;

use super::i18n::{self, Lang};
use super::settings_window::SettingsView;
use super::task_table::{TaskTableData, TaskTableDelegate};
use super::theme::{self, Palette};

/// 主窗口根视图。
pub struct MainView {
    pub(crate) tasks_manager: TaskManager,
    pub(crate) scheduler: SchedulerHandle,
    pub(crate) settings: SettingsService,
    tray: Arc<Mutex<Option<Tray>>>,
    latest_version: Arc<Mutex<Option<String>>>,
    self_ref: WeakEntity<Self>,
    pub(crate) palette: Arc<RwLock<Palette>>,
    pub(crate) lang: Lang,

    // 列表状态
    tasks_list: Vec<TaskRecord>,
    missing_files: HashSet<i64>,
    speeds: HashMap<i64, u64>,
    total_speed: u64,
    /// 上次写入托盘 tooltip 的文本（未变化时不重复调用 Shell_NotifyIcon）
    last_tooltip: Option<String>,
    filter: String,
    sort: TaskSort,
    sort_menu_open: bool,
    selected: Option<i64>,
    checked: HashSet<i64>,

    // 弹窗状态
    show_add: bool,
    add_initialized: bool,
    parse_status: Option<Result<ProbeResult, String>>,
    parsing: bool,
    applied_file_name: Option<String>,
    add_error: Option<String>,
    // 保存路径（仅展示，通过文件夹选择按钮修改）
    dir_display: String,
    // 复制反馈：刚复制的字段（"name"/"url"/"dir"），1.5s 后清除
    copied_hint: Option<&'static str>,
    show_delete: bool,
    delete_with_files: bool,

    // 窗口句柄（关闭=隐藏复用；被真正销毁时清空，托盘可重开）。
    // 注意：gpui_kit::open_window 的根视图是 base::Root（非 MainView），
    // downcast::<MainView>() 必然失败，因此这里保存 AnyWindowHandle 而非 WindowHandle<MainView>。
    window_handle: Option<AnyWindowHandle>,

    // 设置面板：不再单独开窗口，作为主窗口内的浮层渲染。
    show_settings: bool,
    settings_panel: Option<Entity<SettingsView>>,

    // 输入状态（首次渲染时创建，需 Window）
    inputs: Option<Inputs>,

    // 任务表格（DataTable 实体的创建同样需要 Window，故首次渲染时创建）
    table: Option<Entity<TableState<TaskTableDelegate>>>,
    /// 文件名列当前宽度（随窗口宽度重算；0 表示尚未计算）
    table_name_width: f32,
    /// 是否已注册窗口尺寸变化监听（窗口销毁后重置）
    bounds_observed: bool,
    /// 当前窗口是否以“后台小尺寸”创建（用户打开时需要恢复常规尺寸）
    background_window: bool,
    /// 主窗口当前是否隐藏到托盘
    hidden: bool,
    /// 后台释放定时器代号：打开窗口/重新定时会自增，旧定时器发现代号不符就放弃
    release_timer_gen: u64,
    /// 正在执行“释放资源”重启，避免重复触发
    releasing: bool,
}

struct Inputs {
    url: Entity<InputState>,
    file_name: Entity<InputState>,
    threads: Entity<InputState>,
    search: Entity<InputState>,
}

impl MainView {
    pub fn new(cx: &mut Context<Self>, shared: &crate::app::SharedState) -> Self {
        let settings = shared.settings.get();
        let palette = theme::resolve(&settings.theme);
        // 启动时加载已有任务列表
        let tasks_list = match shared.tasks.list_tasks("", TaskSort::CreatedDesc) {
            Ok(list) => {
                log::info!("启动加载任务列表: {} 条", list.len());
                list
            }
            Err(e) => {
                log::warn!("启动加载任务列表失败: {e}");
                Vec::new()
            }
        };
        Self {
            tasks_manager: shared.tasks.clone(),
            scheduler: shared.scheduler.clone(),
            settings: shared.settings.clone(),
            tray: shared.tray.clone(),
            latest_version: shared.latest_version.clone(),
            self_ref: cx.weak_entity(),
            palette: Arc::new(RwLock::new(palette)),
            lang: Lang::resolve(&settings.language),
            tasks_list,
            missing_files: HashSet::new(),
            speeds: HashMap::new(),
            total_speed: 0,
            last_tooltip: None,
            filter: String::new(),
            sort: TaskSort::CreatedDesc,
            sort_menu_open: false,
            selected: None,
            checked: HashSet::new(),
            show_add: false,
            add_initialized: false,
            parse_status: None,
            parsing: false,
            applied_file_name: None,
            add_error: None,
            dir_display: settings.download_dir.to_string_lossy().into_owned(),
            copied_hint: None,
            show_delete: false,
            delete_with_files: false,
            window_handle: None,
            show_settings: false,
            settings_panel: None,
            inputs: None,
            table: None,
            table_name_width: 0.,
            bounds_observed: false,
            background_window: false,
            hidden: false,
            release_timer_gen: 0,
            releasing: false,
        }
    }

    // ---------- 数据 ----------

    fn reload(&mut self) {
        match self.tasks_manager.list_tasks(&self.filter, self.sort) {
            Ok(tasks) => {
                self.missing_files = tasks
                    .iter()
                    .filter(|t| !Self::file_exists(t))
                    .map(|t| t.id)
                    .collect();
                // 清理已删除任务的残留速度条目，避免长期运行后 map 只增不减
                let ids: HashSet<i64> = tasks.iter().map(|t| t.id).collect();
                self.speeds.retain(|id, _| ids.contains(id));
                self.tasks_list = tasks;
            }
            Err(e) => log::warn!("加载任务列表失败: {e}"),
        }
    }

    fn file_exists(task: &TaskRecord) -> bool {
        PathBuf::from(&task.save_dir).join(&task.file_name).exists()
    }

    /// 引擎事件处理（UI 事件循环回调）。
    pub fn on_event(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::TaskRemoved { .. } | AppEvent::TaskStatusChanged { .. } => {
                self.reload();
                self.sync_table(cx);
                cx.notify();
            }
            AppEvent::Tick {
                tasks,
                total_speed,
            } => {
                // 进度原地更新：只改对应行与速度表，不做整表深拷贝。
                for p in &tasks {
                    self.speeds.insert(p.task_id, p.speed);
                    if let Some(task) = self.tasks_list.iter_mut().find(|t| t.id == p.task_id) {
                        task.downloaded_bytes = p.downloaded as i64;
                        if task.total_size <= 0 {
                            task.total_size = p.total;
                        }
                    }
                }
                self.sync_progress_table(&tasks, cx);
                // 总速度未变化时不重绘整个视图（表格自己已按进度刷新）
                if total_speed != self.total_speed {
                    self.total_speed = total_speed;
                    self.update_tray_tooltip();
                    cx.notify();
                }
            }
            AppEvent::ShutdownComplete => {
                log::info!("引擎已退出，关闭应用");
                // 先移除托盘图标，避免退出过程中残留僵尸图标
                drop(self.tray.lock().unwrap().take());
                cx.quit();
                // 兜底：3s 内未完成退出则强制结束进程，
                // 避免平台层清理卡死导致窗口残留且无响应
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    log::warn!("正常退出超时，强制结束进程");
                    std::process::exit(0);
                });
            }
        }
    }

    pub(crate) fn update_tray_tooltip(&mut self) {
        let text = format!(
            "{} {}",
            i18n::tr("total_speed", self.lang),
            i18n::format_speed(self.total_speed)
        );
        if self.last_tooltip.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_tooltip = Some(text.clone());
        if let Some(tray) = self.tray.lock().unwrap().as_ref() {
            tray.set_tooltip(&text);
        }
    }

    /// 释放只在"窗口可见"时有意义的 UI 缓存（隐藏到托盘/真正销毁时调用）。
    fn release_ui_caches(&mut self) {
        self.table = None;
        self.inputs = None;
        self.add_initialized = false;
        self.show_settings = false;
        self.settings_panel = None;
        let had_filter = !self.filter.is_empty();
        self.filter.clear();
        if had_filter {
            self.reload();
        }
    }

    /// 关闭到托盘：隐藏后释放 UI 缓存，并启动“后台静默释放”定时器。
    pub fn on_hidden_to_tray(&mut self, cx: &mut Context<Self>) {
        self.hidden = true;
        self.release_ui_caches();
        log::info!("主窗口已隐藏到托盘，UI 缓存已释放");
        // 隐藏窗口不再重绘，避免渲染路径把刚释放的表格/输入框又重建回来。
        if !self.background_window {
            self.arm_release_timer(cx);
        }
    }

    /// 打开窗口/重新显示时取消后台释放定时器。
    fn cancel_release_timer(&mut self) {
        self.release_timer_gen = self.release_timer_gen.wrapping_add(1);
    }

    /// 在隐藏 30 分钟后真正释放资源（重启进程，OS 回收全部 GPU/堆内存）。
    ///
    /// 有活动下载（downloading/waiting）时不打断，30 分钟后再检查。
    fn arm_release_timer(&mut self, cx: &mut Context<Self>) {
        self.release_timer_gen = self.release_timer_gen.wrapping_add(1);
        let generation = self.release_timer_gen;
        let weak = self.self_ref.clone();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(background_release_delay())
                .await;
            let _ = cx.update(|cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.release_timer_gen != generation || !this.hidden {
                        return;
                    }
                    if this.has_active_downloads() {
                        log::info!("后台释放定时器触发，但仍有下载任务，30 分钟后再检查");
                        this.arm_release_timer(cx);
                        return;
                    }
                    this.restart_for_release();
                });
            });
        })
        .detach();
    }

    fn has_active_downloads(&self) -> bool {
        self.tasks_list
            .iter()
            .any(|t| t.status == "downloading" || t.status == "waiting")
    }

    /// 启动一个等待本进程退出的替代实例，然后走正常退出流程。
    ///
    /// 进程退出后 OS 会回收隐藏窗口的 D3D11/GPU 与堆内存；新实例以 `--minimized`
    /// 启动并用极小窗口常驻，后台占用回到最低。只在本进程退出后由替代实例接管
    /// 单实例互斥体，因此不会互相抢锁。
    fn restart_for_release(&mut self) {
        if self.releasing {
            return;
        }
        self.releasing = true;
        self.release_timer_gen = self.release_timer_gen.wrapping_add(1);
        let exe = std::env::current_exe().ok();
        if let Some(exe) = exe {
            let mut cmd = std::process::Command::new(exe);
            cmd.arg("--relaunch-after")
                .arg(std::process::id().to_string())
                .arg("--minimized");
            #[cfg(target_os = "windows")]
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            match cmd.spawn() {
                Ok(child) => log::info!("已启动后台替代实例 PID={}", child.id()),
                Err(e) => {
                    log::error!("启动后台替代实例失败，取消本次释放: {e}");
                    self.releasing = false;
                    return;
                }
            }
        } else {
            self.releasing = false;
            return;
        }
        log::info!("后台静默释放：退出当前进程，由替代实例接管");
        // 正常退出：引擎落盘后发 ShutdownComplete，UI 收到后 cx.quit()。
        self.scheduler.shutdown();
        // 兜底：若退出流程卡住，6s 后强制结束（数据由 SQLite WAL 保证）。
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(6));
            std::process::exit(0);
        });
    }

    /// 窗口关闭回调（App 级 on_window_closed 转发）。
    ///
    /// 正常"关闭到托盘"已在 `on_window_should_close` 里拦截为隐藏，不会走到这里；
    /// 这里只处理窗口真的被销毁（退出/系统关闭）的情况。
    pub fn on_window_closed(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if let Some(handle) = &self.window_handle {
            if handle.window_id() == id {
                self.window_handle = None;
                self.bounds_observed = false;
                self.table_name_width = 0.;
                self.hidden = true;
                self.background_window = false;
                self.cancel_release_timer();
                self.release_ui_caches();
                log::info!("主窗口已销毁，UI 资源已释放");
                cx.notify();
            }
        }
    }

    /// 打开主窗口；已打开/已隐藏则显示并置前（FR-49/FR-51）。
    ///
    /// 静态方法：不能在视图更新（update 租约）期间调用，
    /// 否则打开窗口触发的渲染会重入更新导致 panic。
    pub fn ensure_window(cx: &mut App, view: &Entity<Self>) {
        Self::ensure_window_opts(cx, view, false);
    }

    /// 创建/显示主窗口。`background=true` 时以极小尺寸创建，供托盘/自启常驻，
    /// 避免在后台占用整套全尺寸 D3D 纹理；用户打开时再恢复常规尺寸。
    pub fn ensure_window_opts(cx: &mut App, view: &Entity<Self>, background: bool) {
        let handle = {
            let state = view.read(cx);
            state.window_handle.clone()
        };
        if let Some(handle) = handle {
            let background_window = view.read(cx).background_window;
            view.update(cx, |v, _| {
                v.cancel_release_timer();
                v.hidden = false;
                if background_window {
                    v.background_window = false;
                }
            });
            if background_window {
                // 后台小窗口放大：必须走 gpui 的 resize（异步派发 SetWindowPos），
                // 让 WM_SIZE 在 update 之外处理；在 update 内同步 SetWindowPos
                // 会丢失尺寸更新，视口停留在 200×200，画面只铺左上角。
                // 放大后再显示，避免用户看到 200×200 的一帧闪烁。
                let show_handle = handle.clone();
                if handle
                    .update(cx, |_, window, _| {
                        window.resize(size(px(1000.0), px(640.0)));
                    })
                    .is_ok()
                {
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                        let _ = show_handle.update(cx, |_, window, _| {
                            set_native_window_visible(window, true);
                            window.activate_window();
                        });
                    })
                    .detach();
                    return;
                }
            } else {
                // 窗口仍存活（可能是 SW_HIDE 的驻留窗口）→ 显示并置前
                if handle
                    .update(cx, |_, window, _| {
                        // 注意：activate_window() 只会从"最小化"恢复，不会显示 SW_HIDE 的窗口
                        set_native_window_visible(window, true);
                        window.activate_window();
                    })
                    .is_ok()
                {
                    return;
                }
            }
            view.update(cx, |v, _| v.window_handle = None);
        }
        let options = super::main_window_options(cx, background);
        let entity = view.clone();
        let hide_entity = entity.clone();
        match gpui_kit::open_window(options, cx, move |window, app| {
            window.set_window_title(crate::store::db::APP_NAME);
            // 关闭（X / Alt+F4）：不销毁窗口，只隐藏到托盘。
            // 销毁重建会让 gpui/D3D11 每轮多占约 64 MiB 提交 / 93 MiB GPU（见性能优化方案 R0）。
            window.on_window_should_close(app, move |window, app| {
                set_native_window_visible(window, false);
                hide_entity.update(app, |view, cx| view.on_hidden_to_tray(cx));
                log::info!("主窗口已隐藏到托盘（窗口保留复用）");
                false
            });
            entity.clone()
        }) {
            Ok((any_handle, _)) => {
                view.update(cx, |v, _| {
                    v.window_handle = Some(any_handle);
                    v.background_window = background;
                    v.hidden = background;
                    v.cancel_release_timer();
                });
            }
            Err(e) => log::error!("打开主窗口失败: {e}"),
        }
    }

    /// 隐藏主窗口（`--minimized` 自启时使用；不销毁，保留 HWND 作为后台唤醒句柄）。
    ///
    /// 注意：这里不启动 30 分钟释放定时器——后台小窗口本身已是最低占用，
    /// 再次重启只会造成无意义的进程抖动。定时器只在“用户打开过、再关闭”后启动。
    pub fn hide_window(cx: &mut App, view: &Entity<Self>) {
        let handle = view.read(cx).window_handle.clone();
        view.update(cx, |v, _| {
            v.hidden = true;
            v.cancel_release_timer();
        });
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| set_native_window_visible(window, false));
        }
    }

    // ---------- 交互 ----------

    fn on_add_clicked(&mut self, cx: &mut Context<Self>) {
        self.show_add = true;
        self.add_initialized = false;
        self.parse_status = None;
        self.parsing = false;
        self.applied_file_name = None;
        self.add_error = None;
        cx.notify();
    }

    fn on_delete_clicked(&mut self, cx: &mut Context<Self>) {
        if self.checked.is_empty() {
            return;
        }
        self.show_delete = true;
        self.delete_with_files = false;
        cx.notify();
    }

    /// 展开/收起排序下拉菜单。
    fn on_sort_clicked(&mut self, cx: &mut Context<Self>) {
        self.sort_menu_open = !self.sort_menu_open;
        cx.notify();
    }

    /// 下拉选择排序方式（FR-15：选择后立即生效并收起菜单）。
    fn on_sort_select(&mut self, sort: TaskSort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.sort_menu_open = false;
        self.reload();
        self.sync_table(cx);
        cx.notify();
    }

    fn on_theme_clicked(&mut self, cx: &mut Context<Self>) {
        let new_theme = {
            let s = self.settings.get();
            theme::toggle(&s.theme).to_string()
        };
        if let Err(e) = self.settings.update(|s| s.theme = new_theme) {
            log::error!("保存主题设置失败: {e}");
        }
        let palette = self.settings.get().theme;
        *self.palette.write().unwrap() = theme::resolve(&palette);
        // 同步 gpui-component 主题（DataTable 等组件从 cx.theme() 取色）
        {
            let p = *self.palette.read().unwrap();
            theme::apply_component_theme(cx, &palette, &p);
        }
        self.sync_table(cx);
        if let Some(panel) = &self.settings_panel {
            panel.update(cx, |v, cx| {
                v.apply_theme(cx);
            });
        }
        cx.notify();
    }

    /// 打开/关闭设置浮层（不再创建独立窗口，避免第二套 D3D 资源）。
    fn on_settings_clicked(&mut self, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        if !self.show_settings {
            // 关闭时释放设置面板（含 5 个 InputState 的文本布局缓存）
            self.settings_panel = None;
        }
        cx.notify();
    }

    pub(crate) fn select_task(&mut self, id: i64, cx: &mut Context<Self>) {
        self.selected = if self.selected == Some(id) {
            None
        } else {
            Some(id)
        };
        self.sync_table(cx);
        cx.notify();
    }

    pub(crate) fn toggle_check(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.checked.remove(&id) {
            self.checked.insert(id);
        }
        self.sync_table(cx);
        cx.notify();
    }

    // ---------- 任务表格（DataTable） ----------

    /// 构造供表格委托渲染的数据快照。
    fn table_data(&self) -> TaskTableData {
        TaskTableData {
            rows: self.tasks_list.clone(),
            speeds: self.speeds.clone(),
            missing: self.missing_files.clone(),
            checked: self.checked.clone(),
            selected: self.selected,
            lang: self.lang,
            palette: *self.palette.read().unwrap(),
            name_width: self.table_name_width,
        }
    }

    /// 窗口尺寸变化时重算文件名列宽度，并刷新表格列定义。
    fn update_table_width(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_width =
            super::task_table::name_column_width(window.viewport_size().width.as_f32());
        if (self.table_name_width - name_width).abs() < 0.5 {
            return;
        }
        self.table_name_width = name_width;
        if let Some(table) = self.table.clone() {
            table.update(cx, |state, cx| {
                state.delegate_mut().data.name_width = name_width;
                state.refresh(cx);
            });
        }
        cx.notify();
    }

    /// 获取表格实体（首次渲染时创建：`TableState::new` 需要 `&mut Window`）。
    fn ensure_table(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TableState<TaskTableDelegate>> {
        if let Some(table) = &self.table {
            return table.clone();
        }
        let delegate = TaskTableDelegate::new(self.table_data(), cx.entity().downgrade());
        let table = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                // 行选中由视图自行处理（需求 FR-23：再次点击已选中行收起详情），
                // 因此关闭表格内置选中，只借用其表头/列对齐/虚拟滚动。
                .row_selectable(false)
                .col_selectable(false)
                .cell_selectable(false)
                .row_header(false)
                .sortable(false)
                .col_movable(false)
                .col_resizable(false)
        });
        self.table = Some(table.clone());
        table
    }

    /// 把最新列表/速度/选中状态写入表格委托并重绘。
    pub(crate) fn sync_table(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else {
            return;
        };
        let data = self.table_data();
        table.update(cx, |state, cx| {
            state.delegate_mut().data = data;
            cx.notify();
        });
    }

    /// 进度原地更新委托数据 + 刷新表格，避免每个 tick 深拷贝整张任务表。
    fn sync_progress_table(&mut self, updates: &[TaskProgress], cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else {
            return;
        };
        table.update(cx, |state, cx| {
            let data = &mut state.delegate_mut().data;
            for p in updates {
                if let Some(row) = data.rows.iter_mut().find(|row| row.id == p.task_id) {
                    row.downloaded_bytes = p.downloaded as i64;
                    if row.total_size <= 0 {
                        row.total_size = p.total;
                    }
                }
                data.speeds.insert(p.task_id, p.speed);
            }
            cx.notify();
        });
    }

    /// 语言切换：列名由委托的 `column()` 提供，需刷新表格列定义。
    pub(crate) fn on_lang_changed(&mut self, lang: Lang, cx: &mut Context<Self>) {
        self.lang = lang;
        self.update_tray_tooltip();
        self.sync_table(cx);
        if let Some(table) = self.table.clone() {
            table.update(cx, |state, cx| state.refresh(cx));
        }
        cx.notify();
    }

    fn on_parse_clicked(&mut self, cx: &mut App) {
        let Some(inputs) = &self.inputs else {
            return;
        };
        let url = inputs.url.read(cx).value().to_string();
        if url.trim().is_empty() {
            self.parse_status = Some(Err(i18n::tr("err_empty_url", self.lang).to_string()));
            return;
        }
        self.parsing = true;
        self.parse_status = None;
        let Some(view) = self.self_ref.upgrade() else {
            return;
        };
        let tasks = self.tasks_manager.clone();
        cx.spawn(async move |cx| {
            let result = cx
                .background_executor()
                .spawn(async move { tasks.parse_url_with_settings(&url) })
                .await;
            let _ = cx.update(|cx| {
                view.update(cx, |this, cx| {
                    this.parsing = false;
                    this.parse_status = Some(result.map_err(|e| e.to_string()));
                    cx.notify();
                })
            });
        })
        .detach();
    }

    /// 打开系统文件夹选择对话框（仅目录，单选），选择后更新展示路径。
    fn on_open_dir_picker(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(i18n::tr("add_pick_dir_prompt", self.lang).into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let dir = dir.display().to_string();
            let _ = cx.update(|app| {
                view.update(app, |this, cx| {
                    this.dir_display = dir;
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn on_confirm_add(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else {
            return;
        };
        let url = inputs.url.read(cx).value().to_string();
        let file_name = inputs.file_name.read(cx).value().to_string();
        let save_dir = self.dir_display.clone();
        let threads: u32 = inputs
            .threads
            .read(cx)
            .value()
            .parse()
            .unwrap_or_else(|_| self.settings.get().default_threads);

        if url.trim().is_empty() {
            self.add_error = Some(i18n::tr("err_empty_url", self.lang).to_string());
            cx.notify();
            return;
        }
        if file_name.trim().is_empty() {
            self.add_error = Some(i18n::tr("err_empty_name", self.lang).to_string());
            cx.notify();
            return;
        }
        // 解析得到的文件大小随任务落库（未知为 -1，下载时再探测）
        let total_size = match &self.parse_status {
            Some(Ok(probe)) => probe.size.map(|s| s as i64).unwrap_or(-1),
            _ => -1,
        };
        match self
            .tasks_manager
            .add_task(&url, &file_name, &save_dir, threads, total_size)
        {
            Ok(_) => {
                self.show_add = false;
                self.add_error = None;
                self.reload();
                self.sync_table(cx);
            }
            Err(e) => {
                self.add_error = Some(format!("{}: {e}", i18n::tr("err_add_failed", self.lang)));
            }
        }
        cx.notify();
    }

    fn on_confirm_delete(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.checked.iter().copied().collect();
        self.tasks_manager.delete(&ids, self.delete_with_files);
        self.checked.clear();
        if self.selected.is_some() && !self.tasks_list.iter().any(|t| t.id == self.selected.unwrap()) {
            self.selected = None;
        }
        self.show_delete = false;
        self.reload();
        self.sync_table(cx);
        cx.notify();
    }

    /// 底部"使用代理"开关：与设置代理模式联动——
    /// 关闭时切到"不使用"；开启时已有 host+port 则切"自定义代理"，否则"系统代理"。
    fn on_proxy_toggle(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.get().proxy_enabled;
        let result = self.settings.update(|s| {
            s.proxy_enabled = !enabled;
            if !s.proxy_enabled {
                s.proxy_mode = "none".to_string();
            } else if !s.proxy_host.trim().is_empty() && s.proxy_port > 0 {
                s.proxy_mode = "custom".to_string();
            } else {
                s.proxy_mode = "system".to_string();
            }
        });
        if let Err(e) = result {
            log::error!("保存代理开关失败: {e}");
        }
        cx.notify();
    }

    // ---------- 渲染 ----------

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inputs.is_some() {
            return;
        }
        let url = cx.new(|cx| InputState::new(window, cx));
        let file_name = cx.new(|cx| InputState::new(window, cx));
        let threads = cx.new(|cx| InputState::new(window, cx));
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n::tr("search_placeholder", self.lang))
        });
        cx.observe(&search, |this, input, cx| {
            this.filter = input.read(cx).value().to_string();
            this.reload();
            this.sync_table(cx);
            cx.notify();
        })
        .detach();
        self.inputs = Some(Inputs {
            url,
            file_name,
            threads,
            search,
        });
    }

    /// 弹窗打开时用默认值重置输入（需要 Window）。
    fn init_add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_initialized {
            return;
        }
        let settings = self.settings.get();
        let empty = "";
        if let Some(inputs) = &self.inputs {
            inputs
                .url
                .update(cx, |state, cx| state.set_value(empty, window, cx));
            inputs
                .file_name
                .update(cx, |state, cx| state.set_value(empty, window, cx));
            inputs
                .threads
                .update(cx, |state, cx| state.set_value(settings.default_threads.to_string(), window, cx));
        }
        self.dir_display = settings.download_dir.to_string_lossy().into_owned();
        self.add_initialized = true;
    }

    /// 解析成功后把文件名回填输入框（需要 Window）。
    fn apply_parsed_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(probe)) = &self.parse_status else {
            return;
        };
        let Some(name) = &probe.file_name else {
            return;
        };
        if self.applied_file_name.as_deref() == Some(name.as_str()) {
            return;
        }
        if let Some(inputs) = &self.inputs {
            inputs
                .file_name
                .update(cx, |state, cx| state.set_value(name.clone(), window, cx));
        }
        self.applied_file_name = Some(name.clone());
    }

    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let add_view = cx.entity();
        let delete_view = add_view.clone();
        let sort_view = add_view.clone();
        let theme_view = add_view.clone();
        let settings_view = add_view.clone();
        let sort_label = match self.sort {
            TaskSort::CreatedDesc => "sort_created_desc",
            TaskSort::CreatedAsc => "sort_created_asc",
            TaskSort::NameAsc => "sort_name_asc",
            TaskSort::NameDesc => "sort_name_desc",
        };
        let search = self.inputs.as_ref().map(|i| i.search.clone());

        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(46.))
            .border_b_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(
                div()
                    .w(px(110.))
                    .child(filled_button(
                        format!("＋ {}", i18n::tr("toolbar_add", lang)),
                        p.primary,
                        p.on_primary,
                        move |_, _, cx| {
                            add_view.update(cx, |this, cx| this.on_add_clicked(cx))
                        },
                    )),
            )
            .child(
                div()
                    .w(px(110.))
                    .child(filled_button(
                        format!("✕ {}", i18n::tr("toolbar_delete", lang)),
                        p.danger,
                        p.on_danger,
                        move |_, _, cx| {
                            delete_view.update(cx, |this, cx| this.on_delete_clicked(cx))
                        },
                    )),
            )
            .child(
                div()
                    .w(px(200.))
                    .border_1()
                    .border_color(p.border)
                    .rounded_sm()
                    .px_2()
                    .py_1()
                    .bg(p.bg)
                    .child(
                        search
                            .map(|state| Input::new(&state).into_any_element())
                            .unwrap_or_else(|| div().into_any_element()),
                    ),
            )
            .child(button(
                &format!("↕ {}", i18n::tr(sort_label, lang)),
                p,
                move |_, _, cx| {
                    sort_view.update(cx, |this, cx| this.on_sort_clicked(cx))
                },
            ))
            .child(div().flex_1().min_w(px(4.)))
            .child(icon_button(
                "toolbar-theme",
                "◐",
                i18n::tr("toolbar_theme", lang).to_string(),
                p,
                move |_, _, cx| {
                    theme_view.update(cx, |this, cx| this.on_theme_clicked(cx))
                },
            ))
            .child(icon_button(
                "toolbar-settings",
                "⚙",
                i18n::tr("toolbar_settings", lang).to_string(),
                p,
                move |_, _, cx| {
                    settings_view.update(cx, |this, cx| this.on_settings_clicked(cx))
                },
            ))
    }

    /// 排序下拉浮层：透明遮罩（点击关闭）+ 按钮下方竖向选项面板。
    ///
    /// 面板 x 坐标按工具栏布局推算（px_3 padding 12 + 新增 110 + gap 8 + 删除 110
    /// + gap 8 + 搜索 200 + gap 8 = 456），新增/删除按钮用固定宽度容器保证该值稳定。
    fn render_sort_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let view = cx.entity();
        let close_view = view.clone();
        let options = [
            (TaskSort::CreatedDesc, "sort_created_desc"),
            (TaskSort::CreatedAsc, "sort_created_asc"),
            (TaskSort::NameAsc, "sort_name_asc"),
            (TaskSort::NameDesc, "sort_name_desc"),
        ];

        div()
            .id("sort-menu-overlay")
            .absolute()
            .top(px(46.))
            .left_0()
            .right_0()
            .bottom_0()
            .child(
                // 透明遮罩：点击面板外区域关闭菜单
                div()
                    .id("sort-menu-dismiss")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .on_click(move |_, _, cx| {
                        close_view.update(cx, |this, cx| {
                            this.sort_menu_open = false;
                            cx.notify();
                        })
                    }),
            )
            .child(
                // 竖向选项面板（后渲染，位于遮罩之上，对齐排序按钮左缘）
                div()
                    .id("sort-menu-panel")
                    .absolute()
                    .top_0()
                    .left(px(456.))
                    .w(px(160.))
                    .flex()
                    .flex_col()
                    .py_1()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .rounded_md()
                    .shadow_md()
                    .children(options.into_iter().map(|(sort, key)| {
                        let active = self.sort == sort;
                        let label = i18n::tr(key, lang);
                        let view = view.clone();
                        sort_option(label, active, p, move |_, _, cx| {
                            view.update(cx, |this, cx| this.on_sort_select(sort, cx))
                        })
                        .into_any_element()
                    })),
            )
    }

    /// 任务表格：表头对齐、列宽、虚拟滚动交给 gpui-component 的 DataTable，
    /// 单元格内容（勾选框/进度条/操作按钮）由 `TaskTableDelegate` 提供。
    ///
    /// 文件名列宽度按窗口可视宽度动态计算（其余列固定），窗口拉宽后文件名列随之变宽，
    /// 列总宽铺满表格区域；窗口尺寸变化由 `observe_window_bounds` 监听。
    fn render_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();

        let name_width =
            super::task_table::name_column_width(window.viewport_size().width.as_f32());
        let existed = self.table.is_some();
        let width_changed = (self.table_name_width - name_width).abs() >= 0.5;
        self.table_name_width = name_width;

        if !self.bounds_observed {
            self.bounds_observed = true;
            cx.observe_window_bounds(window, |this, window, cx| {
                this.update_table_width(window, cx);
            })
            .detach();
        }

        let table = self.ensure_table(window, cx);
        if existed && width_changed {
            table.update(cx, |state, cx| {
                state.delegate_mut().data.name_width = name_width;
                state.refresh(cx);
            });
        }

        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.bg)
            .child(
                DataTable::new(&table)
                    // 行高 44 / 表头 32，与设计文档 4.4.2 的列表规格一致
                    .with_size(Size::Size(px(44.)))
                    .header_row_height(px(32.))
                    .stripe(false)
                    .bordered(false)
                    .scrollbar_visible(true, false),
            )
    }

    /// 复制成功后短暂显示"已复制"提示（1.5s 后自动消失）。
    fn on_copied(&mut self, field: &'static str, cx: &mut Context<Self>) {
        self.copied_hint = Some(field);
        cx.notify();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = cx.update(|app| {
                let _ = view.update(app, |this, cx| {
                    if this.copied_hint == Some(field) {
                        this.copied_hint = None;
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let Some(id) = self.selected else {
            return div();
        };
        let Some(task) = self.tasks_list.iter().find(|t| t.id == id) else {
            return div();
        };
        let task = task.clone();
        let file_path = PathBuf::from(&task.save_dir).join(&task.file_name);
        let reveal_path = file_path.clone();
        let exists = file_path.exists();
        let status = crate::app::events::TaskStatus::from_str(&task.status);
        let view = cx.entity();
        let retry_view = view.clone();
        let close_view = view.clone();
        let copy_name_view = view.clone();
        let copy_url_view = view.clone();
        let copy_dir_view = view.clone();

        div()
            .h(px(128.))
            .flex_none()
            .border_t_1()
            .border_color(p.border)
            .bg(p.surface)
            .px_4()
            .py_2()
            .flex()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_none().text_color(p.text_muted).child(i18n::tr("detail_title", lang)))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("detail-close")
                                    .cursor_pointer()
                                    .text_color(p.text_muted)
                                    .child(i18n::tr("close", lang))
                                    .on_click(move |_, _, cx| {
                                        close_view.update(cx, |this, cx| {
                                            this.selected = None;
                                            cx.notify();
                                        })
                                    }),
                            ),
                    )
                    .child(
                        div().flex().items_center().gap_2()
                            .child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_name", lang))))
                            .child(tooltip_value(
                                format!("detail-open-{}", task.id),
                                task.file_name.clone(),
                                if exists { p.link } else { p.text_muted },
                                true,
                                move |_, _, _| {
                                    let path = file_path.clone();
                                    let _ = crate::platform::open_path(&path);
                                },
                            ))
                            .child(copy_button("detail-name", task.file_name.clone(), p, move |_, _, cx| {
                                copy_name_view.update(cx, |this, cx| this.on_copied("name", cx))
                            }))
                            .when(self.copied_hint == Some("name"), |d| {
                                d.child(div().flex_none().text_color(p.success).child(i18n::tr("copied", lang)))
                            })
                            .child(div().flex_none().text_color(p.text_muted).child(i18n::format_size(task.total_size))),
                    )
                    .child(
                        div().flex().items_center().gap_2()
                            .child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_url", lang))))
                            .child(tooltip_value(
                                format!("detail-url-{}", task.id),
                                task.url.clone(),
                                p.text_muted,
                                false,
                                |_, _, _| {},
                            ))
                            .child(copy_button("detail-url", task.url.clone(), p, move |_, _, cx| {
                                copy_url_view.update(cx, |this, cx| this.on_copied("url", cx))
                            }))
                            .when(self.copied_hint == Some("url"), |d| {
                                d.child(div().flex_none().text_color(p.success).child(i18n::tr("copied", lang)))
                            }),
                    )
                    .child(
                        div().flex().items_center().gap_2()
                            .child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_path", lang))))
                            .child(tooltip_value(
                                format!("detail-reveal-{}", task.id),
                                task.save_dir.clone(),
                                p.link,
                                true,
                                move |_, _, _| {
                                    let path = reveal_path.clone();
                                    let _ = crate::platform::reveal_in_explorer(&path);
                                },
                            ))
                            .child(copy_button("detail-dir", task.save_dir.clone(), p, move |_, _, cx| {
                                copy_dir_view.update(cx, |this, cx| this.on_copied("dir", cx))
                            }))
                            .when(self.copied_hint == Some("dir"), |d| {
                                d.child(div().flex_none().text_color(p.success).child(i18n::tr("copied", lang)))
                            }),
                    ),
            )
            .child(
                div()
                    .min_w(px(240.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().flex().gap_2().child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_created", lang)))).child(div().truncate().text_color(p.text).child(task.created_at.clone())))
                    .child(
                        div().flex().gap_2()
                            .child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_file_status", lang))))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(if exists { p.success } else { p.danger })
                                    .child(i18n::tr(if exists { "file_exists" } else { "file_missing" }, lang)),
                            ),
                    )
                    .child(
                        div().flex().gap_2().items_center()
                            .child(div().flex_none().text_color(p.text_muted).child(format!("{}:", i18n::tr("detail_task_status", lang))))
                            .child(div().truncate().text_color(p.text).child(i18n::tr(
                                match status {
                                    crate::app::events::TaskStatus::Waiting => "status_waiting",
                                    crate::app::events::TaskStatus::Downloading => "status_downloading",
                                    crate::app::events::TaskStatus::Paused => "status_paused",
                                    crate::app::events::TaskStatus::Completed => "status_completed",
                                    crate::app::events::TaskStatus::Failed => "status_failed",
                                },
                                lang,
                            ))),
                    )
                    .when(
                        status == crate::app::events::TaskStatus::Failed,
                        |d| {
                            d.child(div().flex().child(button(i18n::tr("action_retry", lang), p, move |_, _, cx| {
                                retry_view.update(cx, |this, _| this.scheduler.retry(id))
                            })))
                        },
                    ),
            )
    }

    /// 惰性创建设置面板实体（作为主窗口浮层渲染）。
    fn ensure_settings_panel(&mut self, cx: &mut Context<Self>) -> Entity<SettingsView> {
        if let Some(panel) = &self.settings_panel {
            return panel.clone();
        }
        let settings = self.settings.clone();
        let palette = self.palette.clone();
        let latest_version = self.latest_version.clone();
        let main_view = self.self_ref.clone();
        let panel = cx.new(move |cx| {
            SettingsView::new(cx, settings, palette, main_view, latest_version)
        });
        self.settings_panel = Some(panel.clone());
        panel
    }

    /// 设置浮层：铺满主窗口的遮罩 + 居中面板（不再创建第二个窗口）。
    fn render_settings_overlay(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = *self.palette.read().unwrap();
        let panel = self.ensure_settings_panel(cx);
        let close_view = cx.entity();

        div()
            .id("settings-overlay")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(p.overlay)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            // 遮罩吃掉点击，避免穿透到下面的任务列表
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .w(px(620.))
                    .h_full()
                    .max_h(px(700.))
                    .flex()
                    .flex_col()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .rounded_md()
                    .overflow_hidden()
                    .child(panel)
                    .child(
                        div()
                            .id("settings-close")
                            .absolute()
                            .top(px(10.))
                            .right(px(12.))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(p.text_muted)
                            .hover(|s| s.bg(p.surface_hover))
                            .child("✕")
                            .on_click(move |_, _, cx| {
                                close_view.update(cx, |this, cx| {
                                    this.show_settings = false;
                                    this.settings_panel = None;
                                    cx.notify();
                                })
                            }),
                    ),
            )
    }

    fn render_bottom(&self, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let proxy_enabled = self.settings.get().proxy_enabled;
        let view = cx.entity();

        div()
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_t_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(
                div()
                    .id("bottom-proxy-box")
                    .size(px(16.))
                    .border_1()
                    .border_color(p.border)
                    .rounded_sm()
                    .when(proxy_enabled, |d| d.bg(p.primary))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.on_proxy_toggle(cx))
                    }),
            )
            .child(div().text_color(p.text_muted).child(i18n::tr("proxy_toggle", lang)))
            .child(div().flex_1())
            .child(
                div()
                    .text_color(p.text_muted)
                    .child(format!(
                        "{} {}",
                        i18n::tr("total_speed", lang),
                        i18n::format_speed(self.total_speed)
                    )),
            )
    }

    fn render_add_dialog(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let view = cx.entity();
        let url_input = self.inputs.as_ref().map(|i| i.url.clone());
        let name_input = self.inputs.as_ref().map(|i| i.file_name.clone());
        let threads_input = self.inputs.as_ref().map(|i| i.threads.clone());
        let parse_status = self.parse_status.clone();
        let parsing = self.parsing;
        let add_error = self.add_error.clone();
        let dir_display = self.dir_display.clone();
        // 解析成功后展开文件名/保存路径/线程数等字段（FR-04）
        let parsed = matches!(&self.parse_status, Some(Ok(_)));
        let close_view = view.clone();
        let cancel_view = view.clone();
        let parse_view = view.clone();
        let confirm_view = view.clone();
        let browse_view = view.clone();

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(p.overlay)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(520.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .child(
                        div().flex().items_center()
                            .child(div().text_color(p.text).child(i18n::tr("add_title", lang)))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("add-close")
                                    .cursor_pointer()
                                    .text_color(p.text_muted)
                                    .child(i18n::tr("close", lang))
                                    .on_click(move |_, _, cx| {
                                        close_view.update(cx, |this, cx| {
                                            this.show_add = false;
                                            cx.notify();
                                        })
                                    }),
                            ),
                    )
                    .child(
                        div().flex().items_center().gap_2()
                            .child(div().w(px(70.)).text_color(p.text_muted).child(format!("{}:", i18n::tr("add_url", lang))))
                            .child(input_box(url_input, p))
                            .child(filled_button(
                                i18n::tr("add_parse", lang),
                                p.primary,
                                p.on_primary,
                                move |_, _, cx| {
                                    parse_view.update(cx, |this, cx| this.on_parse_clicked(cx))
                                },
                            )),
                    )
                    .when(parsing || parse_status.is_some(), |d| {
                        d.child(
                            div()
                                .pl(px(78.))
                                .text_color(if matches!(&parse_status, Some(Ok(_))) {
                                    p.success
                                } else {
                                    p.text_muted
                                })
                                .child(match &parse_status {
                                    Some(Ok(probe)) => {
                                        let text = if let Some(size) = probe.size {
                                            i18n::format_size(size as i64)
                                        } else {
                                            i18n::tr("size_unknown", lang).to_string()
                                        };
                                        if probe.supports_range {
                                            text
                                        } else {
                                            format!("{text} · 单线程")
                                        }
                                    }
                                    Some(Err(e)) => e.clone(),
                                    None => i18n::tr("parsing", lang).to_string(),
                                }),
                        )
                    })
                    // 解析成功后展开的字段（FR-04）
                    .when(parsed, |d| {
                        d.child(
                            div().flex().items_center().gap_2()
                                .child(div().w(px(70.)).text_color(p.text_muted).child(format!("{}", i18n::tr("add_name", lang))))
                                .child(input_box(name_input, p)),
                        )
                        // 保存路径单独一行；仅展示不可编辑，通过"浏览"按钮选择目录
                        .child(
                            div().flex().items_center().gap_2()
                                .child(div().w(px(70.)).text_color(p.text_muted).child(format!("{}", i18n::tr("add_save_dir", lang))))
                                .child(
                                    div()
                                        .flex_1()
                                        .border_1()
                                        .border_color(p.border)
                                        .rounded_sm()
                                        .px_2()
                                        .py_1()
                                        .bg(p.bg)
                                        .text_color(p.text)
                                        .child(dir_display.clone()),
                                )
                                .child(button(i18n::tr("add_browse", lang), p, move |_, _, cx| {
                                    browse_view.update(cx, |this, cx| this.on_open_dir_picker(cx))
                                })),
                        )
                        // 线程数放最后
                        .child(
                            div().flex().items_center().gap_2()
                                .child(div().w(px(70.)).text_color(p.text_muted).child(format!("{}", i18n::tr("add_threads", lang))))
                                .child(div().w(px(80.)).child(input_box(threads_input, p))),
                        )
                    })
                    .when(add_error.is_some(), |d| {
                        d.child(
                            div()
                                .text_color(p.danger)
                                .child(add_error.clone().unwrap_or_default()),
                        )
                    })
                    .child(
                        div().flex().justify_end().gap_2()
                            .child(button(i18n::tr("cancel", lang), p, move |_, _, cx| {
                                cancel_view.update(cx, |this, cx| {
                                    this.show_add = false;
                                    cx.notify();
                                })
                            }))
                            .when(parsed, |d| {
                                d.child(filled_button(
                                    i18n::tr("add_confirm", lang),
                                    p.primary,
                                    p.on_primary,
                                    move |_, _, cx| {
                                        confirm_view.update(cx, |this, cx| this.on_confirm_add(cx))
                                    },
                                ))
                            }),
                    ),
            )
    }

    fn render_delete_dialog(&mut self, cx: &mut Context<Self>) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let count = self.checked.len();
        let with_files = self.delete_with_files;
        let view = cx.entity();
        let close_view = view.clone();
        let cancel_view = view.clone();
        let confirm_view = view.clone();
        let records_view = view.clone();
        let files_view = view.clone();

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .bg(p.overlay)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(360.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .child(
                        div().flex().items_center()
                            .child(div().text_color(p.text).child(i18n::tr("delete_title", lang)))
                            .child(div().flex_1())
                            .child(div().text_color(p.text_muted).child(format!("{count}")))
                            .child(
                                div()
                                    .id("delete-close")
                                    .ml_2()
                                    .cursor_pointer()
                                    .text_color(p.text_muted)
                                    .child(i18n::tr("close", lang))
                                    .on_click(move |_, _, cx| {
                                        close_view.update(cx, |this, cx| {
                                            this.show_delete = false;
                                            cx.notify();
                                        })
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("delete-records-option")
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(14.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(p.border)
                                    .when(!with_files, |d| d.bg(p.primary)),
                            )
                            .child(div().text_color(p.text).child(i18n::tr("delete_records_only", lang)))
                            .on_click(move |_, _, cx| {
                                records_view.update(cx, |this, cx| {
                                    this.delete_with_files = false;
                                    cx.notify();
                                })
                            }),
                    )
                    .child(
                        div()
                            .id("delete-files-option")
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(14.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(p.border)
                                    .when(with_files, |d| d.bg(p.danger)),
                            )
                            .child(div().text_color(p.text).child(i18n::tr("delete_with_files", lang)))
                            .on_click(move |_, _, cx| {
                                files_view.update(cx, |this, cx| {
                                    this.delete_with_files = true;
                                    cx.notify();
                                })
                            }),
                    )
                    .child(
                        div().flex().justify_end().gap_2()
                            .child(button(i18n::tr("cancel", lang), p, move |_, _, cx| {
                                cancel_view.update(cx, |this, cx| {
                                    this.show_delete = false;
                                    cx.notify();
                                })
                            }))
                            .child(filled_button(
                                i18n::tr("delete_confirm", lang),
                                p.danger,
                                p.on_danger,
                                move |_, _, cx| {
                                    confirm_view.update(cx, |this, cx| this.on_confirm_delete(cx))
                                },
                            )),
                    ),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_inputs(window, cx);
        self.init_add_dialog(window, cx);
        self.apply_parsed_name(window, cx);
        let p = *self.palette.read().unwrap();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .child(self.render_toolbar(cx))
            .child(self.render_list(window, cx))
            .when(self.selected.is_some(), |d| d.child(self.render_detail(cx)))
            .child(self.render_bottom(cx))
            .when(self.show_add, |d| {
                d.child(self.render_add_dialog(window, cx))
            })
            .when(self.show_delete, |d| {
                d.child(self.render_delete_dialog(cx))
            })
            // 浮层最后渲染，确保覆盖在列表/详情之上（后渲染的在上层）
            .when(self.sort_menu_open, |d| {
                d.child(self.render_sort_menu(cx))
            })
            // 设置面板最上层（覆盖所有弹窗/菜单）
            .when(self.show_settings, |d| {
                d.child(self.render_settings_overlay(cx))
            })
    }
}

/// 通用按钮（文本标签 + 可选图标符号）。
fn button(
    label: impl Into<String>,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(label.clone())
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .text_color(p.text)
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .active(|s| s.opacity(0.8))
        .child(label)
        .on_click(on_click)
}

/// 纯图标按钮（工具栏右侧主题/设置）：固定方形、悬停 tooltip。
fn icon_button(
    id: &'static str,
    icon: &'static str,
    label: String,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip = label.clone();
    div()
        .id(id)
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .text_color(p.text)
        .text_lg()
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .active(|s| s.opacity(0.8))
        .aria_label(label)
        .child(icon)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_click(on_click)
}

/// 填充式按钮（品牌主色 / 危险色背景，工具栏主操作用）。
fn filled_button(
    label: impl Into<String>,
    fill: Rgba,
    foreground: Rgba,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(label.clone())
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(fill)
        .bg(fill)
        .text_color(foreground)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(label)
        .on_click(on_click)
}

/// 详情面板长文本字段：单行截断，悬停时用 tooltip 显示完整内容。
fn tooltip_value(
    id: String,
    text: String,
    color: Rgba,
    clickable: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip = wrap_tooltip_text(&text);
    div()
        .id(id)
        .min_w(px(0.))
        .flex_1()
        .truncate()
        .text_color(color)
        .when(clickable, |d| d.cursor_pointer())
        .child(text)
        .on_click(on_click)
        .tooltip(move |window, cx| {
            // 自定义内容：固定宽度 + 预先按字符断行，保证超长 URL/路径完整可见
            let text = tip.clone();
            Tooltip::element(move |_, _| div().w(px(560.)).text_sm().child(text.clone()))
                .build(window, cx)
        })
}

/// tooltip 换行：超长 URL/路径没有空格，按固定字符数插入换行，
/// 避免整个 tooltip 被单行撑出屏幕。
fn wrap_tooltip_text(text: &str) -> String {
    const PER_LINE: usize = 80;
    let mut out = String::with_capacity(text.len() + text.len() / PER_LINE + 1);
    for (i, ch) in text.chars().enumerate() {
        if i > 0 && i % PER_LINE == 0 {
            out.push('\n');
        }
        out.push(ch);
    }
    out
}

/// 复制到剪贴板的小图标按钮。
fn copy_button(
    id: &'static str,
    text: String,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(format!("copy-{id}"))
        .flex_none()
        .cursor_pointer()
        .text_color(p.text_muted)
        .hover(|s| s.text_color(p.primary))
        .child("⧉")
        .on_click(move |ev, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            on_click(ev, window, cx);
        })
}

/// 排序下拉选项（竖向菜单项，当前项高亮）。
fn sort_option(
    label: &'static str,
    active: bool,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(format!("sort-option-{label}"))
        .w_full()
        .h(px(32.))
        .flex()
        .items_center()
        .px_3()
        .text_sm()
        .when(active, |d| d.bg(p.primary).text_color(gpui_kit::white()))
        .when(!active, |d| d.bg(p.surface).text_color(p.text))
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .child(label)
        .on_click(on_click)
}

/// 输入框容器。
fn input_box(state: Option<Entity<InputState>>, p: Palette) -> Div {
    div()
        .flex_1()
        .border_1()
        .border_color(p.border)
        .rounded_sm()
        .px_2()
        .py_1()
        .bg(p.bg)
        .text_color(p.text)
        .child(
            state
                .map(|s| Input::new(&s).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
        )
}

/// 显示/隐藏原生窗口（Windows）。
///
/// 关闭主窗口时只 `SW_HIDE`、不销毁：gpui 的窗口销毁路径不会把 D3D11 资源还给系统
/// （实测每次重建窗口多占约 64 MiB 提交 / 93 MiB GPU），隐藏复用可避免该增长。
#[cfg(target_os = "windows")]
fn set_native_window_visible(window: &mut Window, visible: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(raw) = handle.as_raw() {
        let hwnd = HWND(raw.hwnd.get() as *mut core::ffi::c_void);
        unsafe {
            let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn set_native_window_visible(_window: &mut Window, _visible: bool) {}

/// 隐藏 30 分钟后真正释放资源（重启进程）；可用环境变量覆盖，便于验证。
fn background_release_delay() -> Duration {
    std::env::var("SENANO_BG_RELEASE_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(30 * 60))
}
