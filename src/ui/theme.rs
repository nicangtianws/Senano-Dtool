//! 主题系统：深/浅两套调色板（需求 FR-17/FR-18，设计文档 4.4.3）。

use gpui_kit::{App, Hsla, Rgba, rgb, rgba};

/// 界面调色板（随主题即时切换）。
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub danger: Rgba,
    pub success: Rgba,
    pub progress_track: Rgba,
    /// 弹窗遮罩
    pub overlay: Rgba,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg: rgb(0x1e1e1e),
            surface: rgb(0x252526),
            surface_hover: rgb(0x2f2f30),
            border: rgb(0x3f3f46),
            text: rgb(0xe8e8e8),
            text_muted: rgb(0x9a9a9a),
            accent: rgb(0x2f81f7),
            danger: rgb(0xe5534b),
            success: rgb(0x3fb950),
            progress_track: rgb(0x3f3f46),
            overlay: rgba(0x00000099),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: rgb(0xf5f5f5),
            surface: rgb(0xffffff),
            surface_hover: rgb(0xe8e8e8),
            border: rgb(0xd4d4d8),
            text: rgb(0x1f2328),
            text_muted: rgb(0x6b7280),
            accent: rgb(0x1a73e8),
            danger: rgb(0xd1242f),
            success: rgb(0x1a7f37),
            progress_track: rgb(0xe4e4e7),
            overlay: rgba(0x00000055),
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
    t.selection = p.accent.into();
    t.table_hover = p.surface_hover.into();
    t.table_row_border = p.border.into();
    t.table_head_foreground = p.text_muted.into();
    t.table_active_border = p.accent.into();

    let bg: Hsla = p.bg.into();
    let surface: Hsla = p.surface.into();
    let hover: Hsla = p.surface_hover.into();
    let accent: Hsla = p.accent.into();
    t.tokens.table = bg.into();
    t.tokens.table_head = surface.into();
    t.tokens.table_even = surface.into();
    t.tokens.table_active = hover.into();
    t.tokens.accent = accent.into();
}
