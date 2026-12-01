//! 设置面板：表单布局（左 label + 右控件，需求 3.2 节）。
//!
//! 现在作为主窗口内的浮层渲染（`MainView::render_settings_overlay`），
//! 不再创建独立的 gpui 窗口，避免每个窗口一整套 D3D11 纹理。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use gpui_kit::base::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::settings::SettingsService;
use crate::platform;

use super::i18n::{self, Lang};
use super::main_window::MainView;
use super::theme::{self, Palette};

/// 关于页展示信息（T-02/T-03 已确定）。
const ABOUT_AUTHOR: &str = "Himeno Sena";
const ABOUT_HOMEPAGE: &str = "https://himenosena.top/";

/// 设置窗口视图。
///
/// 现在作为主窗口内的浮层渲染（不再单独开窗口），持有主视图的弱引用以避免引用环。
pub struct SettingsView {
    settings: SettingsService,
    palette: Arc<RwLock<Palette>>,
    main_view: WeakEntity<MainView>,
    latest_version: Arc<Mutex<Option<String>>>,
    lang: Lang,
    inputs: Option<SettingsInputs>,
    /// 浏览选择目录后待写入只读输入框的路径（在下一帧拿到 Window 后 set_value，
    /// 避免重建全部输入框导致其他未保存的编辑丢失）。
    pending_download_dir: Option<PathBuf>,
}

struct SettingsInputs {
    threads: Entity<InputState>,
    download_dir: Entity<InputState>,
    proxy_host: Entity<InputState>,
    proxy_port: Entity<InputState>,
    user_agent: Entity<InputState>,
}

impl SettingsView {
    pub fn new(
        _cx: &mut Context<Self>,
        settings: SettingsService,
        palette: Arc<RwLock<Palette>>,
        main_view: WeakEntity<MainView>,
        latest_version: Arc<Mutex<Option<String>>>,
    ) -> Self {
        let lang = Lang::resolve(&settings.get().language);
        Self {
            settings,
            palette,
            main_view,
            latest_version,
            lang,
            inputs: None,
            pending_download_dir: None,
        }
    }

    /// 主题变化后刷新自身与主窗口（由 MainView 调用）。
    pub fn apply_theme(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// 语言变化后刷新主窗口。
    fn refresh_lang(&mut self, cx: &mut Context<Self>) {
        self.lang = Lang::resolve(&self.settings.get().language);
        if let Some(main) = self.main_view.upgrade() {
            main.update(cx, |view, cx| {
                view.on_lang_changed(self.lang, cx);
            });
        }
        cx.notify();
    }

    fn set_theme(&mut self, theme: &str, cx: &mut Context<Self>) {
        if let Err(e) = self.settings.update(|s| s.theme = theme.to_string()) {
            log::error!("保存主题失败: {e}");
        }
        let resolved = self.settings.get().theme;
        *self.palette.write().unwrap() = theme::resolve(&resolved);
        if let Some(main) = self.main_view.upgrade() {
            main.update(cx, |view, cx| {
                let theme = view.settings.get().theme;
                let p = theme::resolve(&theme);
                *view.palette.write().unwrap() = p;
                // 同步 gpui-component 主题（DataTable 取色）与表格快照
                theme::apply_component_theme(cx, &theme, &p);
                view.sync_table(cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.get().theme;
        let next = match current.as_str() {
            "dark" => "light",
            "light" => "system",
            _ => "dark",
        };
        self.set_theme(next, cx);
    }

    fn cycle_language(&mut self, cx: &mut Context<Self>) {
        let current = self.lang;
        let next = current.cycle();
        if let Err(e) = self.settings.update(|s| s.language = next.as_setting().to_string()) {
            log::error!("保存语言失败: {e}");
        }
        self.refresh_lang(cx);
    }

    fn toggle_auto_start(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.get().auto_start;
        match platform::autostart::set_enabled(!enabled) {
            Ok(()) => {
                let _ = self.settings.update(|s| s.auto_start = !enabled);
            }
            Err(e) => log::error!("开机自启设置失败: {e}"),
        }
        cx.notify();
    }

    fn set_proxy_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        // 与底部"使用代理"开关联动：选"不使用"即关闭代理，选其他模式即开启
        let _ = self.settings.update(|s| {
            s.proxy_mode = mode.to_string();
            s.proxy_enabled = mode != "none";
        });
        cx.notify();
    }

    fn set_proxy_type(&mut self, proxy_type: &str, cx: &mut Context<Self>) {
        let _ = self.settings.update(|s| s.proxy_type = proxy_type.to_string());
        cx.notify();
    }

    fn toggle_check_update(&mut self, cx: &mut Context<Self>) {
        let enabled = self.settings.get().check_update;
        let _ = self.settings.update(|s| s.check_update = !enabled);
        cx.notify();
    }

    /// 选择“默认保存路径”：仅允许选择文件夹，路径展示框只读。
    fn on_pick_download_dir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(i18n::tr("add_pick_dir_prompt", self.lang).into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = cx.update(|app| {
                this.update(app, |this, cx| {
                    if let Err(e) = this.settings.update(|s| s.download_dir = dir.clone()) {
                        log::error!("保存默认保存路径失败: {e}");
                    }
                    // 下一帧在 ensure_inputs 里用 set_value 更新只读输入框，
                    // 其他输入框（代理等）保持用户正在编辑的内容。
                    this.pending_download_dir = Some(dir);
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inputs) = &self.inputs {
            // 只更新只读的保存路径，其余输入框保持原样（不清空未保存的编辑）。
            if let Some(dir) = self.pending_download_dir.take() {
                let state = inputs.download_dir.clone();
                state.update(cx, |state, cx| {
                    state.set_value(dir.to_string_lossy().into_owned(), window, cx);
                });
                cx.notify();
            }
            return;
        }
        let settings = self.settings.get();
        let threads = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(settings.default_threads.to_string(), window, cx);
            state
        });
        // 只读输入框：不可编辑，但保留鼠标框选/复制能力
        let download_dir = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_readonly(true, cx);
            state.set_value(
                settings.download_dir.to_string_lossy().into_owned(),
                window,
                cx,
            );
            state
        });
        let proxy_host = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(settings.proxy_host.clone(), window, cx);
            state
        });
        let proxy_port = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(settings.proxy_port.to_string(), window, cx);
            state
        });
        let user_agent = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(i18n::tr("settings_user_agent_hint", Lang::resolve(&settings.language)));
            state.set_value(settings.user_agent.clone(), window, cx);
            state
        });

        let settings_service = self.settings.clone();
        cx.observe(&threads, move |this, input, cx| {
            let value = input.read(cx).value().to_string();
            if let Ok(v) = value.parse::<u32>() {
                let _ = settings_service.update(|s| s.default_threads = v.clamp(1, 32));
                this.notify_inputs(cx);
            }
        })
        .detach();
        let settings_service = self.settings.clone();
        cx.observe(&proxy_host, move |this, input, cx| {
            let value = input.read(cx).value().to_string();
            let _ = settings_service.update(|s| s.proxy_host = value);
            this.notify_inputs(cx);
        })
        .detach();
        let settings_service = self.settings.clone();
        cx.observe(&proxy_port, move |this, input, cx| {
            let value = input.read(cx).value().to_string();
            if let Ok(v) = value.parse::<u16>() {
                let _ = settings_service.update(|s| s.proxy_port = v);
                this.notify_inputs(cx);
            }
        })
        .detach();
        let settings_service = self.settings.clone();
        cx.observe(&user_agent, move |this, input, cx| {
            let value = input.read(cx).value().to_string();
            let _ = settings_service.update(|s| s.user_agent = value);
            this.notify_inputs(cx);
        })
        .detach();

        self.inputs = Some(SettingsInputs {
            threads,
            download_dir,
            proxy_host,
            proxy_port,
            user_agent,
        });
    }

    fn notify_inputs(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn render_row(
        &self,
        label: &'static str,
        control: impl IntoElement,
    ) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .w(px(160.))
                    .flex_none()
                    .text_color(p.text_muted)
                    .child(i18n::tr(label, lang)),
            )
            .child(control)
    }

    fn render_toggle(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let p = *self.palette.read().unwrap();
        self.render_row(
            label,
            div()
                .id(id)
                .size(px(18.))
                .border_1()
                .border_color(p.border)
                .rounded_sm()
                .when(checked, |d| d.bg(p.primary))
                .cursor_pointer()
                .on_click(on_click),
        )
    }

    fn render_cycle(
        &self,
        id: &'static str,
        label: &'static str,
        value: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let p = *self.palette.read().unwrap();
        self.render_row(
            label,
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(p.border)
                .bg(p.surface)
                .text_color(p.text)
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .child(value)
                .on_click(on_click),
        )
    }

    /// 单选按钮组（横向排列）：options 为 (值, 显示文本 key, 是否选中)。
    fn render_radio_group(
        &self,
        label: &'static str,
        options: Vec<(&'static str, &'static str, bool)>,
        on_select: impl Fn(&'static str, &mut Window, &mut App) + 'static,
    ) -> Div {
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let on_select: std::rc::Rc<dyn Fn(&'static str, &mut Window, &mut App)> =
            std::rc::Rc::new(on_select);
        self.render_row(
            label,
            div().flex().items_center().gap_4().children(options.into_iter().map(
                |(value, text, selected)| {
                    let cb = on_select.clone();
                    div()
                        .id(format!("radio-{label}-{value}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(
                            div()
                                .size(px(14.))
                                .flex_none()
                                .rounded_full()
                                .border_1()
                                .border_color(if selected { p.primary } else { p.border })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(selected, |d| {
                                    d.child(div().size(px(7.)).rounded_full().bg(p.primary))
                                }),
                        )
                        .child(div().text_color(p.text).child(i18n::tr(text, lang)))
                        .on_click(move |_, window, cx| cb(value, window, cx))
                        .into_any_element()
                },
            )),
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_inputs(window, cx);
        let p = *self.palette.read().unwrap();
        let lang = self.lang;
        let settings = self.settings.get();
        let view = cx.entity();

        let theme_label = match settings.theme.as_str() {
            "dark" => "theme_dark",
            "light" => "theme_light",
            _ => "theme_system",
        };
        let lang_label = match lang {
            Lang::Zh => "lang_zh",
            Lang::En => "lang_en",
        };

        let theme_view = view.clone();
        let lang_view = view.clone();
        let autostart_view = view.clone();
        let proxy_view = view.clone();
        let proxy_type_view = view.clone();
        let update_view = view.clone();
        let homepage_view = view.clone();
        let browse_view = view.clone();

        let threads_input = self.inputs.as_ref().map(|i| i.threads.clone());
        let dir_input = self.inputs.as_ref().map(|i| i.download_dir.clone());
        let host_input = self.inputs.as_ref().map(|i| i.proxy_host.clone());
        let port_input = self.inputs.as_ref().map(|i| i.proxy_port.clone());
        let ua_input = self.inputs.as_ref().map(|i| i.user_agent.clone());

        let current_version = platform::app_version().to_string();
        let latest = self
            .latest_version
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "-".into());

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .text_color(p.text)
                    .text_lg()
                    .child(i18n::tr("settings_title", lang)),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    // ---- 常规 ----
                    .child(section_title(i18n::tr("settings_general", lang), p))
                    .child(self.render_toggle(
                        "toggle-auto-start",
                        "settings_auto_start",
                        settings.auto_start,
                        move |_, _, cx| {
                            autostart_view.update(cx, |this, cx| this.toggle_auto_start(cx))
                        },
                    ))
                    .child(self.render_cycle(
                        "cycle-theme",
                        "settings_theme",
                        i18n::tr(theme_label, lang),
                        move |_, _, cx| {
                            theme_view.update(cx, |this, cx| this.cycle_theme(cx))
                        },
                    ))
                    .child(self.render_row(
                        "settings_threads",
                        input_box(threads_input, p),
                    ))
                    .child(self.render_cycle(
                        "cycle-language",
                        "settings_language",
                        i18n::tr(lang_label, lang),
                        move |_, _, cx| {
                            lang_view.update(cx, |this, cx| this.cycle_language(cx))
                        },
                    ))
                    .child(self.render_row(
                        "settings_download_dir",
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                // 只读输入框：不可编辑，但可以鼠标框选/复制；
                                // 路径只能通过右侧“浏览...”选择目录来修改
                                input_box_flex(dir_input, p),
                            )
                            .child(button(
                                i18n::tr("add_browse", lang),
                                p,
                                move |_, _, cx| {
                                    browse_view.update(cx, |this, cx| {
                                        this.on_pick_download_dir(cx)
                                    })
                                },
                            )),
                    ))
                    // ---- 代理 ----
                    .child(section_title(i18n::tr("settings_proxy", lang), p))
                    .child(self.render_radio_group(
                        "settings_proxy",
                        vec![
                            ("none", "proxy_none", !matches!(settings.proxy_mode.as_str(), "system" | "custom")),
                            ("system", "proxy_system", settings.proxy_mode == "system"),
                            ("custom", "proxy_custom", settings.proxy_mode == "custom"),
                        ],
                        move |value, _, cx| {
                            proxy_view.update(cx, |this, cx| this.set_proxy_mode(value, cx))
                        },
                    ))
                    .when(settings.proxy_mode == "custom", |d| {
                        d.child(self.render_radio_group(
                            "proxy_type",
                            vec![
                                ("http", "proxy_type_http", settings.proxy_type != "socks5"),
                                ("socks5", "proxy_type_socks5", settings.proxy_type == "socks5"),
                            ],
                            move |value, _, cx| {
                                proxy_type_view.update(cx, |this, cx| this.set_proxy_type(value, cx))
                            },
                        ))
                        .child(self.render_row("proxy_host", input_box(host_input, p)))
                        .child(self.render_row("proxy_port", input_box(port_input, p)))
                    })
                    // User-Agent 紧跟在代理配置下方（留空使用默认 UA）
                    .child(self.render_row("settings_user_agent", input_box(ua_input, p)))
                    // ---- 更新 ----
                    .child(section_title(i18n::tr("settings_update", lang), p))
                    .child(self.render_toggle(
                        "toggle-check-update",
                        "settings_check_update",
                        settings.check_update,
                        move |_, _, cx| {
                            update_view.update(cx, |this, cx| this.toggle_check_update(cx))
                        },
                    ))
                    .child(self.render_row(
                        "current_version",
                        div().text_color(p.text).child(current_version),
                    ))
                    .when(latest != "-", |d| {
                        d.child(self.render_row(
                            "latest_version",
                            div().text_color(p.accent).child(latest),
                        ))
                    })
                    // ---- 关于 ----
                    .child(section_title(i18n::tr("settings_about", lang), p))
                    .child(
                        div().flex().items_center().gap_3().px_4().py_3()
                            // 应用图标：把内嵌 PNG 落到数据目录后用绝对路径加载，
                            // 避免依赖进程工作目录
                            .child(
                                div()
                                    .size(px(120.))
                                    .flex_none()
                                    .rounded_md()
                                    .overflow_hidden()
                                    .child(
                                        gpui_kit::img(platform::app_icon_path())
                                            .size_full()
                                            .object_fit(ObjectFit::Cover),
                                    ),
                            )
                            .child(
                                div().flex().flex_col()
                                    .child(div().text_color(p.text).child(platform::app_display_name()))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(div().text_color(p.text_muted).child(format!("{}:", i18n::tr("about_author", lang))))
                                            .child(div().text_color(p.text).child(ABOUT_AUTHOR)),
                                    )
                                    .child(
                                       div()
                                          .flex()
                                          .gap_2()
                                          .child(div().text_color(p.text_muted).child(format!("{}:", i18n::tr("about_homepage", lang))))
                                          .child(
                                              div()
                                                  .id("about-homepage")
                                                  .text_color(p.link)
                                                  .cursor_pointer()
                                                  .child(ABOUT_HOMEPAGE)
                                                  .on_click(move |_, _, cx| {
                                                      homepage_view.update(cx, |_, _| {
                                                          let _ = platform::open_url(ABOUT_HOMEPAGE);
                                                      })
                                                  }),
                                          ),
                                    )
                            ),
                    ),
            )
    }
}

fn section_title(text: &'static str, p: Palette) -> Div {
    div()
        .flex_none()
        .px_3()
        .pt_3()
        .pb_1()
        .text_color(p.text_muted)
        .text_sm()
        .child(text)
}

fn input_box(state: Option<Entity<InputState>>, p: Palette) -> Div {
    div()
        .w(px(280.))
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

/// 自适应宽度的输入框（用于默认保存路径 + 右侧浏览按钮）。
fn input_box_flex(state: Option<Entity<InputState>>, p: Palette) -> Div {
    div()
        .flex_1()
        .min_w(px(0.))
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

/// 行内次级按钮（如默认保存路径右侧的“浏览...”）。
fn button(
    label: impl Into<String>,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(label.clone())
        .flex_none()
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
