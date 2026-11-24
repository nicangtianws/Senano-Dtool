//! 主题系统：深/浅两套调色板（需求 FR-17/FR-18，设计文档 4.4.3）。

use gpui_kit::{App, Hsla, Rgba, rgb, rgba};

/// 界面调色板（随主题即时切换）。
///
/// 语义色两套主题一一对应（仅取值不同）：
/// - 浅色：Sena / Afternoon Milk Tea（奶油白 + 星奏栗棕 + 琥珀金 + 樱花粉）
/// - 深色：Sena / Midnight Cocoa（午夜咖啡 + 栗木棕 + 琥珀金 + 暮樱粉）
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    /// 页面背景
    pub bg: Rgba,
    /// 内容卡片 / 列表行底色
    pub surface: Rgba,
    /// 悬停背景
    pub surface_hover: Rgba,
    /// 选中任务行背景
    pub selected: Rgba,
    /// 边框
    pub border: Rgba,
    /// 主要文字
    pub text: Rgba,
    /// 次要文字
    pub text_muted: Rgba,
    /// 品牌主色（按钮/复选框/单选/排序高亮）
    pub primary: Rgba,
    /// 主色按钮上的文字/图标颜色
    pub on_primary: Rgba,
    /// 琥珀金强调色（下载速度、版本号等关键数据）
    pub accent: Rgba,
    /// 超链接
    pub link: Rgba,
    /// 错误状态
    pub danger: Rgba,
    /// 危险色按钮上的文字/图标颜色
    pub on_danger: Rgba,
    /// 完成状态
    pub success: Rgba,
    /// 暂停状态
    pub paused: Rgba,
    /// 下载进度条填充
    pub progress: Rgba,
    /// 进度条背景（未完成部分）
    pub progress_track: Rgba,
    /// 弹窗遮罩
    pub overlay: Rgba,
}

impl Palette {
    /// 深色：Sena / Midnight Cocoa。
    pub fn dark() -> Self {
        Self {
            bg: rgb(0x211B19),
            surface: rgb(0x392E29),
            surface_hover: rgb(0x40332D),
            selected: rgb(0x49382F),
            border: rgb(0x514139),
            text: rgb(0xF4E9DD),
            text_muted: rgb(0xB5A397),
            primary: rgb(0xC18A65),
            on_primary: rgb(0x211B19),
            accent: rgb(0xE2AC58),
            link: rgb(0xD5A9B1),
            danger: rgb(0xE18484),
            on_danger: rgb(0x211B19),
            success: rgb(0x8FB99A),
            paused: rgb(0xD3AC72),
            progress: rgb(0xC18A65),
            progress_track: rgb(0x514139),
            overlay: rgba(0x00000099),
        }
    }

    /// 浅色：Sena / Afternoon Milk Tea。
    pub fn light() -> Self {
        Self {
            bg: rgb(0xFFF9F2),
            surface: rgb(0xFFFFFF),
            surface_hover: rgb(0xFAF0E8),
            selected: rgb(0xF5E8DC),
            border: rgb(0xE9DCCF),
            text: rgb(0x49372F),
            text_muted: rgb(0x927D70),
            primary: rgb(0xA66F50),
            on_primary: rgb(0xFFF9F2),
            accent: rgb(0xD99B43),
            link: rgb(0xA66F50),
            danger: rgb(0xD77F7F),
            on_danger: rgb(0x49372F),
            success: rgb(0x82A889),
            paused: rgb(0xC9A46B),
            progress: rgb(0xC58B62),
            progress_track: rgb(0xF0E4D9),
            overlay: rgba(0x49372F55),
        }
    }
}

/// 按设置解析调色板：system 跟随系统深浅色。
pub fn resolve(theme: &str) -> Palette {
    match theme {
        "dark" => Palette::dark(),
        "light" => Palette::light(),
        _ => {
            if crate::platform::system_is_light() {
                Palette::light()
            } else {
                Palette::dark()
            }
        }
    }
}

/// 主题切换（浅↔深）。
pub fn toggle(theme: &str) -> &'static str {
    if theme == "dark" {
        "light"
    } else {
        "dark"
    }
}

/// 按设置判断是否深色主题（system 跟随系统）。
pub fn is_dark(theme: &str) -> bool {
    match theme {
        "dark" => true,
        "light" => false,
        _ => !crate::platform::system_is_light(),
    }
}

/// 把应用调色板同步到 gpui-component 主题。
///
/// 本项目界面元素均用 Palette 手写，只有 DataTable 这类组件库控件通过
/// `cx.theme()` 取色；不同步会出现"深色界面里表格仍是浅色底"的割裂。
pub fn apply_component_theme(cx: &mut App, theme_name: &str, p: &Palette) {
    use gpui_kit::component::{Theme, ThemeMode};

    let mode = if is_dark(theme_name) {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);

    let t = Theme::global_mut(cx);
    t.border = p.border.into();
    t.muted_foreground = p.text_muted.into();
    t.selection = p.primary.into();
    t.table_hover = p.surface_hover.into();
    t.table_row_border = p.border.into();
    t.table_head_foreground = p.text_muted.into();
    t.table_active_border = p.primary.into();

    let bg: Hsla = p.bg.into();
    let surface: Hsla = p.surface.into();
    let selected: Hsla = p.selected.into();
    let primary: Hsla = p.primary.into();
    t.tokens.table = bg.into();
    t.tokens.table_head = surface.into();
    t.tokens.table_even = surface.into();
    t.tokens.table_active = selected.into();
    t.tokens.accent = primary.into();
}
