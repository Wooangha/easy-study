//! The chooser (DESIGN §19): where the easy-study server runs — this computer (the bundled server, with its library
//! folder) or another computer (its address and, the first time, its access code) —, "다음에도 바로 연결", and the
//! app's own settings. The Tauri app's desktop/ui/index.html, as a GPUI view.

use es_shell::config::{self, Theme};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::VERSION;
use crate::app::{EasyStudy, Mode};

impl EasyStudy {
    pub fn render_chooser(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let t = &m.chooser;
        let theme = cx.theme().clone();
        let busy = self.busy.is_some();
        let library = config::library(&self.dirs, &self.config);
        let running = self.local_url.is_some() && self.mode == Mode::Local;

        let status: Option<(SharedString, Hsla)> = if let Some(b) = &self.busy {
            Some((b.clone().into(), theme.foreground))
        } else if let Some(e) = &self.error {
            Some((e.clone().into(), theme.danger))
        } else if let Some(n) = &self.notice {
            Some((n.clone().into(), theme.foreground))
        } else if running {
            Some((t.running.into(), theme.foreground))
        } else {
            None
        };
        let tail = self.local.as_ref().map(|s| s.tail()).unwrap_or_default();
        let log_file = self.dirs.logs.join("server.log").display().to_string();

        let option_head = |id: &'static str, mode: Mode, title: &'static str, hint: &'static str, cx: &mut Context<Self>| {
            h_flex()
                .gap_3()
                .items_start()
                .child(
                    Radio::new(id)
                        .checked(self.mode == mode)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                            this.mode = mode;
                            cx.notify();
                        })),
                )
                .child(v_flex().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_sm().text_color(theme.muted_foreground).child(hint)))
        };

        let library_note = if library.from_env {
            t.library_from_env
        } else if library.is_default {
            t.library_default
        } else {
            t.library_custom
        };
        let local_body = v_flex()
            .gap_2()
            .pl_8()
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t.library_label))
                    .child(div().text_sm().font_family("monospace").child(library.path.display().to_string())),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(library_note))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("pick-library")
                            .small()
                            .outline()
                            .label(t.pick_library)
                            .disabled(busy || library.from_env)
                            .on_click(cx.listener(|this, _, window, cx| this.pick_library(window, cx))),
                    )
                    .when(!library.is_default && !library.from_env, |row| {
                        row.child(
                            Button::new("default-library")
                                .small()
                                .outline()
                                .label(t.use_default)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| this.set_library(None, window, cx))),
                        )
                    })
                    .child(Button::new("open-library").small().ghost().label(t.open_folder).on_click(cx.listener(|this, _, _, cx| this.open_library_folder(cx)))),
            )
            .when_some(self.pending_library.as_ref(), |body, pending| {
                let path = pending.path.clone();
                body.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(div().text_sm().child(pending.warning.clone()))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("library-yes")
                                        .small()
                                        .primary()
                                        .label(es_i18n::msg().chooser.use_this_folder)
                                        .on_click(cx.listener(move |this, _, window, cx| this.set_library(Some(path.clone()), window, cx))),
                                )
                                .child(Button::new("library-no").small().outline().label(m.common.cancel).on_click(cx.listener(|this, _, _, cx| {
                                    this.pending_library = None;
                                    cx.notify();
                                }))),
                        ),
                )
            });

        let field = |label: &'static str, input: AnyElement| v_flex().gap_1().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label)).child(input);
        let remote_body = v_flex()
            .gap_3()
            .pl_8()
            .child(field(t.address, Input::new(&self.url).disabled(busy).into_any_element()))
            .child(field(t.code, Input::new(&self.code).disabled(busy).into_any_element()))
            .child(div().text_xs().text_color(theme.muted_foreground).child(t.remote_help));

        let theme_choice = |id: &'static str, label: &'static str, value: Theme, cx: &mut Context<Self>| {
            Radio::new(id).label(label).checked(self.config.theme() == value).on_click(cx.listener(move |this, _: &bool, window, cx| this.set_theme(value, window, cx)))
        };

        div().id("chooser").size_full().overflow_y_scroll().child(
            v_flex()
                .w_full()
                .max_w(px(640.))
                .mx_auto()
                .px_6()
                .py_10()
                .gap_6()
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_2xl().font_weight(FontWeight::BOLD).child("easy-study"))
                        .child(div().text_color(theme.muted_foreground).child(t.sub)),
                )
                .when_some(status, |col, (text, color)| {
                    col.child(div().p_3().rounded_md().border_1().border_color(theme.border).text_sm().text_color(color).child(text))
                })
                .when(self.error.is_some() && !tail.is_empty(), |col| {
                    col.child(
                        v_flex()
                            .gap_2()
                            .child(
                                Button::new("toggle-log")
                                    .small()
                                    .ghost()
                                    .label(if self.show_log { format!("▾ {}", t.log_summary) } else { format!("▸ {}", t.log_summary) })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_log = !this.show_log;
                                        cx.notify();
                                    })),
                            )
                            .when(self.show_log, |log| {
                                log.child(div().p_2().rounded_md().bg(theme.muted).text_xs().font_family("monospace").child(tail.join("\n")))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child((t.log_file)(&log_file)))
                            }),
                    )
                })
                .child(
                    v_flex()
                        .gap_5()
                        .child(v_flex().gap_3().child(option_head("mode-local", Mode::Local, t.local_title, t.local_hint, cx)).when(self.mode == Mode::Local, |o| o.child(local_body)))
                        .child(v_flex().gap_3().child(option_head("mode-remote", Mode::Remote, t.remote_title, t.remote_hint, cx)).when(self.mode == Mode::Remote, |o| o.child(remote_body))),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(Checkbox::new("remember").label(t.remember).checked(self.remember).on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.remember = *checked;
                                    cx.notify();
                                })))
                                .child(
                                    Button::new("connect")
                                        .primary()
                                        .label(m.common.connect)
                                        .loading(busy)
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                                ),
                        )
                        .child(div().text_xs().text_color(theme.muted_foreground).child(t.remember_hint)),
                )
                .child(div().h(px(1.)).bg(theme.border))
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t.settings))
                        .child(
                            v_flex().gap_2().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t.theme)).child(
                                h_flex()
                                    .gap_4()
                                    .child(theme_choice("theme-system", t.theme_system, Theme::System, cx))
                                    .child(theme_choice("theme-light", t.theme_light, Theme::Light, cx))
                                    .child(theme_choice("theme-dark", t.theme_dark, Theme::Dark, cx)),
                            ),
                        )
                        .child(div().text_sm().text_color(theme.muted_foreground).child((t.version)(VERSION))),
                ),
        )
    }
}
