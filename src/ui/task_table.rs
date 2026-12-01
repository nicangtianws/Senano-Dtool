//! 任务表格：基于 gpui-component `DataTable` 的委托实现。
//!
//! 表头、列对齐、虚拟滚动、行边框/hover 由表格组件统一负责，
//! 本文件只声明列定义与每类单元格的内容（进度条、暂停/继续/重试按钮等）。

use std::collections::{HashMap, HashSet};

use gpui_kit::component::table::{Column, TableDelegate};
use gpui_kit::{
    AnyElement, App, Context, Div, Edges, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
    prelude::FluentBuilder,
};

use super::i18n::{self, Lang};
use super::main_window::MainView;
use super::theme::Palette;
use crate::app::events::TaskStatus;
use crate::store::db::TaskRecord;

/// 固定列宽（DataTable 按像素分配）。文件名列单独按窗口宽度动态计算（见
/// [`name_column_width`]），其余列保持固定，窗口变宽时只让文件名列吃掉多余空间。
pub const COL_CHECK: f32 = 26.;
pub const COL_INDEX: f32 = 34.;
pub const COL_NAME_MIN: f32 = 190.;
pub const COL_SIZE: f32 = 76.;
pub const COL_STATUS: f32 = 182.;
pub const COL_SPEED: f32 = 78.;
pub const COL_ELAPSED: f32 = 76.;
pub const COL_CREATED: f32 = 104.;

/// 列索引（与 `columns_count` / `column` / `render_td` 的 col_ix 一一对应）。
const COL_CHECK_IX: usize = 0;
const COL_INDEX_IX: usize = 1;
const COL_NAME_IX: usize = 2;
const COL_SIZE_IX: usize = 3;
const COL_STATUS_IX: usize = 4;
const COL_SPEED_IX: usize = 5;
const COL_ELAPSED_IX: usize = 6;
const COL_CREATED_IX: usize = 7;
const COLUMNS: usize = 8;

/// DataTable 末尾固定预留：12px 空列 + 滚动条/边框余量。
const TABLE_TRAILING_RESERVED: f32 = 16.;

/// 依据表格可用宽度计算文件名列宽度：窗口越宽，文件名列越宽（其余列固定）。
///
/// 结果保证不小于 [`COL_NAME_MIN`]；在常见窗口宽度下，各列总宽恰好铺满表格可视区，
/// 不会留下右侧空白，也不会触发水平滚动。
pub fn name_column_width(viewport_width: f32) -> f32 {
    let fixed = COL_CHECK + COL_INDEX + COL_SIZE + COL_STATUS + COL_SPEED + COL_ELAPSED + COL_CREATED;
    (viewport_width - fixed - TABLE_TRAILING_RESERVED)
        .max(COL_NAME_MIN)
        .min(4000.)
}

/// 表格数据快照：由 `MainView` 在数据变化时整体写入。
///
/// 委托不再反向读取视图实体，避免表格渲染期间对同一实体的重入借用。
pub struct TaskTableData {
    pub rows: Vec<TaskRecord>,
    pub speeds: HashMap<i64, u64>,
    pub missing: HashSet<i64>,
    pub checked: HashSet<i64>,
    pub selected: Option<i64>,
    pub lang: Lang,
    pub palette: Palette,
    /// 文件名列宽度（由主视图按窗口宽度计算后写入）
    pub name_width: f32,
}

/// 任务表格委托。
pub struct TaskTableDelegate {
    pub data: TaskTableData,
    /// 弱引用主视图：避免 `MainView -> TableState -> Delegate -> MainView` 的强引用环。
    view: WeakEntity<MainView>,
}

impl TaskTableDelegate {
    pub fn new(data: TaskTableData, view: WeakEntity<MainView>) -> Self {
        Self { data, view }
    }

    fn palette(&self) -> Palette {
        self.data.palette
    }

    /// 单元格容器：充满列宽与行高，内容垂直居中。
    fn cell() -> Div {
        div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
    }
}

/// 可选中单元格：点击整行单元格选中任务（表格自身的行选中被关闭，改由视图处理，
/// 以保留"再次点击已选中行收起详情"的交互，需求 FR-23）。
fn selectable_cell(
    view: WeakEntity<MainView>,
    content: impl IntoElement,
    task_id: i64,
    col_ix: usize,
) -> AnyElement {
    TaskTableDelegate::cell()
        .id(format!("task-cell-{task_id}-{col_ix}"))
        .cursor_pointer()
        .child(content)
        .on_click(move |_, _, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |this, cx| this.select_task(task_id, cx));
            }
        })
        .into_any_element()
}

impl TableDelegate for TaskTableDelegate {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS
    }

    fn rows_count(&self, _: &App) -> usize {
        self.data.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let lang = self.data.lang;
        let (name, width) = match col_ix {
            COL_CHECK_IX => ("", COL_CHECK),
            COL_INDEX_IX => (i18n::tr("col_index", lang), COL_INDEX),
            COL_NAME_IX => (
                i18n::tr("col_name", lang),
                self.data.name_width.max(COL_NAME_MIN),
            ),
            COL_SIZE_IX => (i18n::tr("col_size", lang), COL_SIZE),
            COL_STATUS_IX => (i18n::tr("col_progress", lang), COL_STATUS),
            COL_SPEED_IX => (i18n::tr("col_speed", lang), COL_SPEED),
            COL_ELAPSED_IX => (i18n::tr("col_elapsed", lang), COL_ELAPSED),
            _ => (i18n::tr("col_created", lang), COL_CREATED),
        };
        Column {
            key: SharedString::new(format!("col-{col_ix}")),
            name: SharedString::new(name),
            width: px(width),
            // 文件名列可随窗口拉宽；其余列固定，不允许拖动/缩放
            min_width: px(if col_ix == COL_NAME_IX { COL_NAME_MIN } else { 20. }),
            max_width: px(if col_ix == COL_NAME_IX { 4000. } else { 1200. }),
            // 收紧左右内边距：默认 8px 会让状态列（进度条+百分比+按钮）放不下
            paddings: Some(Edges {
                top: px(0.),
                right: px(6.),
                bottom: px(0.),
                left: px(6.),
            }),
            resizable: false,
            movable: false,
            selectable: false,
            ..Column::default()
        }
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<gpui_kit::component::table::TableState<Self>>,
    ) -> impl IntoElement {
        let p = self.palette();
        div()
            .w_full()
            .text_sm()
            .text_color(p.text_muted)
            .child(self.column(col_ix, cx).name)
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<gpui_kit::component::table::TableState<Self>>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let selected = self
            .data
            .rows
            .get(row_ix)
            .map(|t| self.data.selected == Some(t.id))
            .unwrap_or(false);
        div()
            .id(("task-row", row_ix))
            .bg(if selected { p.selected } else { p.surface })
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<gpui_kit::component::table::TableState<Self>>,
    ) -> impl IntoElement {
        let p = self.palette();
        let lang = self.data.lang;
        let Some(task) = self.data.rows.get(row_ix) else {
            return div().into_any_element();
        };
        let task_id = task.id;
        let status = TaskStatus::from_str(&task.status);
        let missing = self.data.missing.contains(&task_id);
        let checked = self.data.checked.contains(&task_id);
        let speed = self.data.speeds.get(&task_id).copied().unwrap_or(0);
        let progress = if task.total_size > 0 {
            (task.downloaded_bytes as f64 / task.total_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let cell = match col_ix {
            COL_CHECK_IX => {
                let view = self.view.clone();
                Self::cell()
                    .child(
                        div()
                            .id(format!("task-check-{task_id}"))
                            .size(px(14.))
                            .flex_none()
                            .border_1()
                            .border_color(p.border)
                            .rounded_sm()
                            .cursor_pointer()
                            .when(checked, |d| d.bg(p.primary))
                            .on_click(move |_, _, cx| {
                                // 阻止冒泡：勾选不应同时切换详情面板
                                cx.stop_propagation();
                                if let Some(view) = view.upgrade() {
                                    view.update(cx, |this, cx| this.toggle_check(task_id, cx));
                                }
                            }),
                    )
                    .into_any_element()
            }
            COL_INDEX_IX => selectable_cell(
                self.view.clone(),
                div()
                    .text_color(p.text_muted)
                    .child((row_ix + 1).to_string()),
                task_id,
                col_ix,
            ),
            COL_NAME_IX => {
                let color = if missing { p.text_muted } else { p.text };
                selectable_cell(
                    self.view.clone(),
                    div()
                        .truncate()
                        .text_color(color)
                        .child(task.file_name.clone()),
                    task_id,
                    col_ix,
                )
            }
            COL_SIZE_IX => selectable_cell(
                self.view.clone(),
                div()
                    .text_color(p.text_muted)
                    .child(i18n::format_size(task.total_size)),
                task_id,
                col_ix,
            ),
            COL_STATUS_IX => Self::cell()
                .children(Self::status_cell(
                    self.view.clone(),
                    task,
                    progress,
                    p,
                    lang,
                ))
                .into_any_element(),
            COL_SPEED_IX => selectable_cell(
                self.view.clone(),
                div()
                    // 速度用琥珀金强调（关键数据）
                    .text_color(if status == TaskStatus::Downloading {
                        p.accent
                    } else {
                        p.text_muted
                    })
                    .child(if status == TaskStatus::Downloading {
                        i18n::format_speed(speed)
                    } else {
                        "-".to_string()
                    }),
                task_id,
                col_ix,
            ),
            COL_ELAPSED_IX => selectable_cell(
                self.view.clone(),
                div()
                    .text_color(p.text_muted)
                    .child(i18n::format_elapsed(task.elapsed_ms)),
                task_id,
                col_ix,
            ),
            COL_CREATED_IX => selectable_cell(
                self.view.clone(),
                div()
                    .text_color(p.text_muted)
                    .child(task.created_at.chars().take(10).collect::<String>()),
                task_id,
                col_ix,
            ),
            _ => div().into_any_element(),
        };
        cell.into_any_element()
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<gpui_kit::component::table::TableState<Self>>,
    ) -> impl IntoElement {
        let p = self.palette();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.text_muted)
            .child(i18n::tr("list_empty", self.data.lang))
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        let task = self.data.rows.get(row_ix)?;
        let text = match col_ix {
            COL_INDEX_IX => (row_ix + 1).to_string(),
            COL_NAME_IX => task.file_name.clone(),
            COL_SIZE_IX => i18n::format_size(task.total_size),
            COL_SPEED_IX => i18n::format_speed(self.data.speeds.get(&task.id).copied().unwrap_or(0)),
            COL_ELAPSED_IX => i18n::format_elapsed(task.elapsed_ms),
            COL_CREATED_IX => task.created_at.chars().take(10).collect(),
            _ => return None,
        };
        Some(SharedString::new(text))
    }
}

impl TaskTableDelegate {
    /// 状态列：进度条/百分比/暂停、继续、重试按钮（需求 FR-19 第 6 列）。
    fn status_cell(
        view: WeakEntity<MainView>,
        task: &TaskRecord,
        progress: f64,
        p: Palette,
        lang: Lang,
    ) -> Vec<AnyElement> {
        let status = TaskStatus::from_str(&task.status);
        let mut children: Vec<AnyElement> = Vec::new();
        match status {
            TaskStatus::Downloading => {
                let pct = format!("{:.0}%", progress * 100.0);
                children.push(
                    div()
                        .w(px(70.))
                        .flex_none()
                        .h(px(8.))
                        .rounded_full()
                        .bg(p.progress_track)
                        .child(
                            div()
                                .h_full()
                                .w(px((progress * 70.0) as f32))
                                .rounded_full()
                                .bg(p.progress),
                        )
                        .into_any_element(),
                );
                children.push(
                    div()
                        .w(px(32.))
                        .flex_none()
                        .text_color(p.text_muted)
                        .child(pct)
                        .into_any_element(),
                );
                let v = view.clone();
                let id = task.id;
                children.push(action_button(
                    format!("pause-{id}"),
                    i18n::tr("action_pause", lang),
                    p,
                    move |cx| {
                        if let Some(v) = v.upgrade() {
                            v.update(cx, |this, _| this.scheduler.pause(id));
                        }
                    },
                ));
            }
            TaskStatus::Paused => {
                children.push(
                    div()
                        .text_color(p.paused)
                        .child(i18n::tr("status_paused", lang))
                        .into_any_element(),
                );
                let v = view.clone();
                let id = task.id;
                children.push(action_button(
                    format!("resume-{id}"),
                    i18n::tr("action_resume", lang),
                    p,
                    move |cx| {
                        if let Some(v) = v.upgrade() {
                            v.update(cx, |this, _| this.scheduler.resume(id));
                        }
                    },
                ));
            }
            TaskStatus::Waiting => {
                children.push(
                    div()
                        .text_color(p.text_muted)
                        .child(i18n::tr("status_waiting", lang))
                        .into_any_element(),
                );
            }
            TaskStatus::Completed => {
                children.push(
                    div()
                        .text_color(p.success)
                        .child(i18n::tr("status_completed", lang))
                        .into_any_element(),
                );
            }
            TaskStatus::Failed => {
                children.push(
                    div()
                        .text_color(p.danger)
                        .child(i18n::tr("status_failed", lang))
                        .into_any_element(),
                );
                let v = view.clone();
                let id = task.id;
                children.push(action_button(
                    format!("retry-{id}"),
                    i18n::tr("action_retry", lang),
                    p,
                    move |cx| {
                        if let Some(v) = v.upgrade() {
                            v.update(cx, |this, _| this.scheduler.retry(id));
                        }
                    },
                ));
            }
        }
        children
    }
}

/// 状态列内的小按钮（暂停/继续/重试），点击不改变行选中状态。
fn action_button(
    id: String,
    label: &'static str,
    p: Palette,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(p.border)
        .text_color(p.text)
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .child(label)
        .on_click(move |_, _, cx: &mut App| {
            cx.stop_propagation();
            on_click(cx);
        })
        .into_any_element()
}
