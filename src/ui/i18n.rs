//! i18n：轻量文案映射（设计文档 4.4.4，需求 FR-42）。
//!
//! 支持简体中文与英文；`system` 跟随系统语言。

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// 按设置解析：system 跟随系统语言。
    pub fn resolve(setting: &str) -> Lang {
        match setting {
            "zh-CN" => Lang::Zh,
            "en-US" => Lang::En,
            _ => {
                if crate::platform::system_language_is_zh() {
                    Lang::Zh
                } else {
                    Lang::En
                }
            }
        }
    }

    /// 语言设置值（存库）。
    pub fn as_setting(&self) -> &'static str {
        match self {
            Lang::Zh => "zh-CN",
            Lang::En => "en-US",
        }
    }

    /// 切换到下一种语言（设置界面循环切换）。
    pub fn cycle(&self) -> Lang {
        match self {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        }
    }
}

/// 获取文案：按 key 与语言映射，缺失回退中文。
pub fn tr(key: &str, lang: Lang) -> &'static str {
    match lang {
        Lang::En => en(key).unwrap_or_else(|| zh(key)),
        Lang::Zh => zh(key),
    }
}

fn zh(key: &str) -> &'static str {
    match key {
        // 顶部功能栏
        "toolbar_add" => "新增任务",
        "toolbar_delete" => "删除任务",
        "search_placeholder" => "搜索文件名…",
        "toolbar_sort" => "排序",
        "toolbar_theme" => "主题",
        "toolbar_settings" => "设置",
        // 排序方式
        "sort_created_desc" => "创建时间↓",
        "sort_created_asc" => "创建时间↑",
        "sort_name_asc" => "文件名↑",
        "sort_name_desc" => "文件名↓",
        // 列表列
        "col_index" => "#",
        "col_name" => "文件名",
        "col_url" => "下载链接",
        "col_progress" => "进度 / 状态",
        "col_size" => "大小",
        "col_speed" => "速度",
        "col_elapsed" => "耗时",
        "col_created" => "创建日期",
        "list_empty" => "暂无任务",
        // 状态
        "status_waiting" => "排队中",
        "status_downloading" => "下载中",
        "status_paused" => "已暂停",
        "status_completed" => "已完成",
        "status_failed" => "下载失败",
        "action_pause" => "暂停",
        "action_resume" => "继续",
        "action_retry" => "重试",
        "size_unknown" => "大小未知",
        // 底部栏
        "proxy_toggle" => "使用代理",
        "total_speed" => "总速度",
        "tray_tooltip_idle" => "总速度 0 B/s",
        // 任务详情
        "detail_title" => "任务详情",
        "detail_name" => "文件名",
        "detail_url" => "下载链接",
        "detail_path" => "保存路径",
        "copied" => "已复制",
        "detail_size" => "文件大小",
        "detail_created" => "创建时间",
        "detail_file_status" => "文件状态",
        "file_exists" => "文件已存在",
        "file_missing" => "文件不存在",
        "open_file" => "打开文件",
        "open_folder" => "打开目录",
        // 新增弹窗
        "add_title" => "新增下载任务",
        "add_url" => "下载链接",
        "add_parse" => "解析",
        "add_name" => "文件名",
        "add_threads" => "线程数",
        "add_save_dir" => "保存路径",
        "add_browse" => "浏览...",
        "add_pick_dir_prompt" => "选择保存目录",
        "add_confirm" => "新增",
        "cancel" => "取消",
        "parsing" => "解析中…",
        "err_empty_url" => "请输入下载链接",
        "err_empty_name" => "文件名不能为空",
        "err_add_failed" => "新增失败",
        // 删除弹窗
        "delete_title" => "删除任务",
        "delete_records_only" => "仅删除记录",
        "delete_with_files" => "删除下载文件",
        "delete_confirm" => "确认删除",
        // 设置窗口
        "settings_title" => "设置",
        "settings_general" => "常规",
        "settings_auto_start" => "开机自启",
        "settings_theme" => "主题",
        "theme_dark" => "深色",
        "theme_light" => "浅色",
        "theme_system" => "跟随系统",
        "settings_threads" => "默认线程数",
        "settings_language" => "语言",
        "lang_system" => "系统语言",
        "lang_zh" => "简体中文",
        "lang_en" => "English",
        "settings_download_dir" => "下载路径",
        "settings_proxy" => "代理设置",
        "proxy_none" => "不使用",
        "proxy_system" => "系统代理",
        "proxy_custom" => "自定义代理",
        "proxy_type_http" => "HTTP",
        "proxy_type_socks5" => "SOCKS5",
        "proxy_type" => "类型",
        "proxy_host" => "代理地址",
        "proxy_port" => "端口",
        "settings_update" => "更新设置",
        "settings_check_update" => "自动检查更新",
        "current_version" => "当前版本",
        "latest_version" => "最新版本",
        "settings_about" => "关于",
        "about_author" => "作者",
        "about_homepage" => "主页",
        // 托盘
        "tray_open_main" => "打开主界面",
        "tray_pause_all" => "暂停所有任务",
        "tray_resume_all" => "启动所有任务",
        "tray_quit" => "退出应用",
        // 关窗通知
        "notify_title" => "下载器仍在后台运行",
        "notify_body" => "下载任务继续在后台进行，点击下方按钮可打开窗口或退出。",
        "notify_open" => "打开主窗口",
        "notify_quit" => "退出应用",
        // 杂项
        "ok" => "确定",
        "close" => "✕",
        "yes" => "是",
        "no" => "否",
        _ => "",
    }
}

fn en(key: &str) -> Option<&'static str> {
    let v = match key {
        "toolbar_add" => "New Task",
        "toolbar_delete" => "Delete",
        "search_placeholder" => "Search file name…",
        "toolbar_sort" => "Sort",
        "toolbar_theme" => "Theme",
        "toolbar_settings" => "Settings",
        "sort_created_desc" => "Created ↓",
        "sort_created_asc" => "Created ↑",
        "sort_name_asc" => "Name ↑",
        "sort_name_desc" => "Name ↓",
        "col_index" => "#",
        "col_name" => "File Name",
        "col_url" => "Download URL",
        "col_progress" => "Progress / Status",
        "col_size" => "Size",
        "col_speed" => "Speed",
        "col_elapsed" => "Elapsed",
        "col_created" => "Created",
        "list_empty" => "No tasks",
        "status_waiting" => "Queued",
        "status_downloading" => "Downloading",
        "status_paused" => "Paused",
        "status_completed" => "Completed",
        "status_failed" => "Failed",
        "action_pause" => "Pause",
        "action_resume" => "Resume",
        "action_retry" => "Retry",
        "proxy_toggle" => "Use proxy",
        "total_speed" => "Total speed",
        "tray_tooltip_idle" => "Total speed 0 B/s",
        "detail_title" => "Task Details",
        "detail_name" => "File Name",
        "detail_url" => "Download Link",
        "detail_path" => "Save Path",
        "copied" => "Copied",
        "detail_size" => "File Size",
        "detail_created" => "Created",
        "detail_file_status" => "File Status",
        "file_exists" => "File exists",
        "file_missing" => "File missing",
        "open_file" => "Open file",
        "open_folder" => "Open folder",
        "add_title" => "New Download Task",
        "add_url" => "Download URL",
        "add_parse" => "Parse",
        "add_name" => "File Name",
        "add_threads" => "Threads",
        "add_save_dir" => "Save Path",
        "add_browse" => "Browse...",
        "add_pick_dir_prompt" => "Select save directory",
        "add_confirm" => "Add",
        "cancel" => "Cancel",
        "parsing" => "Parsing…",
        "err_empty_url" => "Please enter a URL",
        "err_empty_name" => "File name cannot be empty",
        "err_add_failed" => "Failed to add task",
        "delete_title" => "Delete Tasks",
        "delete_records_only" => "Delete records only",
        "delete_with_files" => "Delete files too",
        "delete_confirm" => "Delete",
        "settings_title" => "Settings",
        "settings_general" => "General",
        "settings_auto_start" => "Auto start",
        "settings_theme" => "Theme",
        "theme_dark" => "Dark",
        "theme_light" => "Light",
        "theme_system" => "System",
        "settings_threads" => "Default threads",
        "settings_language" => "Language",
        "lang_system" => "System",
        "lang_zh" => "简体中文",
        "lang_en" => "English",
        "settings_download_dir" => "Download path",
        "settings_proxy" => "Proxy",
        "proxy_none" => "None",
        "proxy_system" => "System proxy",
        "proxy_custom" => "Custom proxy",
        "proxy_type_http" => "HTTP",
        "proxy_type_socks5" => "SOCKS5",
        "proxy_type" => "Type",
        "proxy_host" => "Host",
        "proxy_port" => "Port",
        "settings_update" => "Updates",
        "settings_check_update" => "Check for updates automatically",
        "current_version" => "Current version",
        "latest_version" => "Latest version",
        "settings_about" => "About",
        "about_author" => "Author",
        "about_homepage" => "Homepage",
        "tray_open_main" => "Open main window",
        "tray_pause_all" => "Pause all tasks",
        "tray_resume_all" => "Resume all tasks",
        "tray_quit" => "Quit",
        "notify_title" => "Downloader is still running",
        "notify_body" => "Downloads continue in the background. Use the buttons below to reopen or quit.",
        "notify_open" => "Open main window",
        "notify_quit" => "Quit",
        "ok" => "OK",
        "close" => "✕",
        "yes" => "Yes",
        "no" => "No",
        _ => return None,
    };
    Some(v)
}

/// 字节数 → 人类可读大小（如 `1.2 MB`）。
pub fn format_size(bytes: i64) -> String {
    if bytes < 0 {
        return "-".into();
    }
    let bytes = bytes as f64;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 速度 → 人类可读（如 `1.2 MB/s`）。
pub fn format_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", format_size(bytes_per_sec as i64))
}

/// 毫秒 → 耗时文本（如 `00:05:32`）。
pub fn format_elapsed(ms: i64) -> String {
    let total_secs = (ms.max(0) / 1000) as u64;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}
