//! The chooser (DESIGN §19): where the easy-study server runs — this computer (the bundled server, with its library
//! folder) or another computer (its address and, the first time, its access code) —, "다음에도 바로 연결", and the
//! app's own settings. The Tauri app's desktop/ui/index.html (and its chooser.css), as a GPUI view.

use std::sync::{Arc, OnceLock};

use es_shell::config::{self, Theme};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::VERSION;
use crate::app::{EasyStudy, Mode};
use crate::palette::{self, Tokens};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

impl EasyStudy {
    pub fn render_chooser(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let t = &m.chooser;
        let tk = palette::tokens(cx);
        let busy = self.busy.is_some();
        let library = config::library(&self.dirs, &self.config);
        let running = self.local_url.is_some() && self.mode == Mode::Local;

        // .status (.error: red and bold).
        let status: Option<(SharedString, bool)> = if let Some(b) = &self.busy {
            Some((b.clone().into(), false))
        } else if let Some(e) = &self.error {
            Some((e.clone().into(), true))
        } else if let Some(n) = &self.notice {
            Some((n.clone().into(), false))
        } else if running {
            Some((t.running.into(), false))
        } else {
            None
        };
        let tail = self.local.as_ref().map(|s| s.tail()).unwrap_or_default();
        let log_file = self.dirs.logs.join("server.log").display().to_string();
        let hint = |text: SharedString| div().text_size(px(13.)).line_height(px(20.)).text_color(tk.muted).child(text);
        let label = |text: &'static str| div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(tk.text_2).child(text);

        let library_note = if library.from_env {
            t.library_from_env
        } else if library.is_default {
            t.library_default
        } else {
            t.library_custom
        };
        let local_body = v_flex()
            .mt(px(12.))
            .ml(px(28.))
            .gap(px(10.))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(label(t.library_label))
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(tk.border)
                            .bg(tk.surface_2)
                            .font_family("monospace")
                            .text_size(px(13.5))
                            .child(library.path.display().to_string()),
                    )
                    .child(hint(library_note.into())),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(secondary("pick-library", t.pick_library, busy || library.from_env, &tk, Box::new(cx.listener(|this, _, window, cx| this.pick_library(window, cx)))))
                    .when(!library.is_default && !library.from_env, |row| {
                        row.child(secondary("default-library", t.use_default, busy, &tk, Box::new(cx.listener(|this, _, window, cx| this.set_library(None, window, cx)))))
                    })
                    .child(link("open-library", t.open_folder, &tk, Box::new(cx.listener(|this, _, _, cx| this.open_library_folder(cx))))),
            )
            .when_some(self.pending_library.as_ref(), |body, pending| {
                let path = pending.path.clone();
                // .confirm
                body.child(
                    v_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(tk.border_strong)
                        .bg(tk.surface_2)
                        .child(div().child(pending.warning.clone()))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(primary(
                                    "library-yes",
                                    t.use_this_folder,
                                    false,
                                    &tk,
                                    Box::new(cx.listener(move |this, _, window, cx| this.set_library(Some(path.clone()), window, cx))),
                                ))
                                .child(secondary(
                                    "library-no",
                                    m.common.cancel,
                                    false,
                                    &tk,
                                    Box::new(cx.listener(|this, _, _, cx| {
                                        this.pending_library = None;
                                        cx.notify();
                                    })),
                                )),
                        ),
                )
            });

        let field = |name: &'static str, input: AnyElement| v_flex().gap(px(4.)).child(label(name)).child(input);
        let remote_body = v_flex()
            .mt(px(12.))
            .ml(px(28.))
            .gap(px(10.))
            .child(field(t.address, Input::new(&self.url).disabled(busy).into_any_element()))
            .child(field(t.code, Input::new(&self.code).disabled(busy).into_any_element()))
            .child(hint(t.remote_help.into()));

        // .option: a white card; the chosen one has the accent border and its ring.
        let option = |id: &'static str, mode: Mode, title: &'static str, about: &'static str, body: AnyElement, cx: &mut Context<Self>| {
            let on = self.mode == mode;
            v_flex()
                .px(px(16.))
                .py(px(14.))
                .rounded(px(12.))
                .bg(tk.surface)
                .border_1()
                .border_color(if on { tk.accent } else { tk.border })
                .when(on, |card| card.shadow(vec![ring(tk.accent)]))
                .child(
                    h_flex()
                        .id(id)
                        .gap(px(12.))
                        .items_start()
                        .when(!busy, |head| {
                            head.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = mode;
                                cx.notify();
                            }))
                        })
                        .child(div().mt(px(4.)).child(radio_dot(on, &tk)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_size(px(13.5)).line_height(px(21.)).text_color(tk.muted).child(about)),
                        ),
                )
                .when(on, |card| card.child(body))
        };

        // .settings: the app's own settings in a card, folded at first (a <details>: its summary unfolds it).
        let theme_choice = |id: &'static str, name: &'static str, value: Theme, cx: &mut Context<Self>| {
            let on = self.config.theme() == value;
            h_flex()
                .id(id)
                .gap(px(6.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .border_1()
                .border_color(if on { tk.accent } else { tk.border_strong })
                .when(on, |pill| pill.bg(tk.accent_soft))
                .text_size(px(14.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.set_theme(value, window, cx)))
                .child(radio_dot(on, &tk))
                .child(name)
        };
        let settings = v_flex()
            .mt(px(24.))
            .px(px(16.))
            .py(px(10.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(tk.surface)
            .border_1()
            .border_color(tk.border)
            .child(
                h_flex()
                    .id("chooser-settings")
                    .gap(px(6.))
                    .py(px(2.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    }))
                    .child(div().text_size(px(9.)).text_color(tk.text_2).child(if self.settings_open { "▼" } else { "▶" }))
                    .child(t.settings),
            )
            .when(self.settings_open, |card| {
                card.child(
                    v_flex()
                        .gap(px(6.))
                        .pb(px(6.))
                        .child(label(t.theme))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(theme_choice("theme-system", t.theme_system, Theme::System, cx))
                                .child(theme_choice("theme-light", t.theme_light, Theme::Light, cx))
                                .child(theme_choice("theme-dark", t.theme_dark, Theme::Dark, cx)),
                        )
                        .child(div().pt(px(10.)).child(hint((t.version)(VERSION).into()))),
                )
            });

        let shortcut = if cfg!(target_os = "macos") { "⌘⇧K" } else { "Ctrl+Shift+K" };
        div().id("chooser").size_full().overflow_y_scroll().bg(tk.bg).text_size(px(15.)).line_height(relative(1.55)).child(
            v_flex()
                .w_full()
                .max_w(px(592.))
                .mx_auto()
                .px(px(16.))
                .py(px(40.))
                // .brand
                .child(
                    h_flex()
                        .gap(px(14.))
                        .mb(px(24.))
                        .child(img(app_icon()).size(px(48.)).flex_none())
                        .child(
                            v_flex()
                                .child(div().text_size(px(22.)).line_height(px(30.)).font_weight(FontWeight::BOLD).child("easy-study"))
                                .child(div().mt(px(2.)).text_color(tk.text_2).child(t.sub)),
                        ),
                )
                .when_some(status, |col, (text, error)| {
                    col.child(
                        div()
                            .mb(px(16.))
                            .px(px(14.))
                            .py(px(12.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(if error { tk.danger } else { tk.border })
                            .bg(if error { tk.danger_soft } else { tk.surface })
                            .text_color(if error { tk.danger } else { tk.text })
                            .when(error, |s| s.font_weight(FontWeight::SEMIBOLD))
                            .child(text)
                            .when(self.error.is_some() && !tail.is_empty(), |s| {
                                s.child(
                                    v_flex()
                                        .mt(px(10.))
                                        .font_weight(FontWeight::NORMAL)
                                        .child(
                                            div()
                                                .id("toggle-log")
                                                .cursor_pointer()
                                                .text_size(px(13.))
                                                .text_color(tk.text_2)
                                                .child(format!("{} {}", if self.show_log { "▾" } else { "▸" }, t.log_summary))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_log = !this.show_log;
                                                    cx.notify();
                                                })),
                                        )
                                        .when(self.show_log, |log| {
                                            log.child(
                                                div()
                                                    .id("server-log")
                                                    .my(px(8.))
                                                    .px(px(10.))
                                                    .py(px(8.))
                                                    .max_h(px(240.))
                                                    .overflow_y_scroll()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(tk.border)
                                                    .bg(tk.surface)
                                                    .text_color(tk.text)
                                                    .font_family("monospace")
                                                    .text_size(px(12.5))
                                                    .child(tail.join("\n")),
                                            )
                                            .child(hint((t.log_file)(&log_file).into()))
                                        }),
                                )
                            }),
                    )
                })
                .child(
                    v_flex()
                        .gap(px(12.))
                        .child(option("mode-local", Mode::Local, t.local_title, t.local_hint, local_body.into_any_element(), cx))
                        .child(option("mode-remote", Mode::Remote, t.remote_title, t.remote_hint, remote_body.into_any_element(), cx)),
                )
                // .actions
                .child(
                    h_flex()
                        .mt(px(16.))
                        .gap(px(12.))
                        .justify_between()
                        .items_center()
                        .child(Checkbox::new("remember").label(t.remember).checked(self.remember).on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.remember = *checked;
                            cx.notify();
                        })))
                        .child(primary("connect", m.common.connect, busy, &tk, Box::new(cx.listener(|this, _, window, cx| this.connect(window, cx))))),
                )
                .child(div().mt(px(8.)).child(hint(t.remember_hint.into())))
                .child(settings)
                .child(div().mt(px(28.)).text_center().child(hint((t.footer)(shortcut).into()))),
        )
    }
}

/// The app's icon (desktop/ui/icon.svg), drawn once.
fn app_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, include_bytes!("../assets/app-icon.svg").to_vec()))).clone()
}

/// The web's focus ring: 3px of the accent at 30 %.
fn ring(accent: Hsla) -> BoxShadow {
    BoxShadow { color: accent.opacity(0.3), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(3.), inset: false }
}

/// A radio button's circle (the cards' and the theme choice's).
fn radio_dot(on: bool, tk: &Tokens) -> Div {
    div()
        .flex_none()
        .size(px(15.))
        .rounded_full()
        .border_1()
        .border_color(if on { tk.accent } else { tk.border_strong })
        .bg(tk.surface)
        .flex()
        .items_center()
        .justify_center()
        .when(on, |dot| dot.child(div().size(px(8.)).rounded_full().bg(tk.accent)))
}

/// `button` (the accent one).
fn primary(id: &'static str, text: &'static str, disabled: bool, tk: &Tokens, on_click: OnClick) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .justify_center()
        .px(px(18.))
        .py(px(8.))
        .rounded(px(8.))
        .bg(tk.accent)
        .text_color(tk.accent_contrast)
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .map(|b| if disabled { b.opacity(0.55) } else { b.cursor_pointer().hover(|s| s.bg(tk.accent_strong)).on_click(on_click) })
}

/// `button.secondary`.
fn secondary(id: &'static str, text: &'static str, disabled: bool, tk: &Tokens, on_click: OnClick) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(tk.border_strong)
        .bg(tk.surface)
        .text_color(tk.text)
        .font_weight(FontWeight::MEDIUM)
        .child(text)
        .map(|b| if disabled { b.opacity(0.55) } else { b.cursor_pointer().hover(|s| s.bg(tk.surface_2)).on_click(on_click) })
}

/// `button.link`.
fn link(id: &'static str, text: &'static str, tk: &Tokens, on_click: OnClick) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .px(px(4.))
        .py(px(6.))
        .text_color(tk.accent)
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(text)
        .on_click(on_click)
}
