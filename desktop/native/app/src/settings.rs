//! 설정 (⌘,; the web client's SettingsDialog.tsx, the desktop parts of the Tauri chooser's "앱 설정"): its head, a
//! list of the sections and the sections on one scrolling page (the list goes to one and follows the scroll). 화면 — the theme. 공부 — the LLM of new chats and digests (the connected server's
//! providers). 데스크톱 앱 — the connection (what opens at launch, 연결 대상 바꾸기) and, on this computer's server,
//! 다른 기기에서 접속: the switch and 접속 코드 새로 만들기 restart the server (after a question), the addresses and the
//! code (shown on demand) once it runs shared. 정보 — the versions, the library folder, the shortcuts.

use std::rc::Rc;

use es_shell::config::{self, Theme};
use es_shell::server;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::EasyStudy;
use crate::workspace::Workspace;
use crate::{ChangeConnection, VERSION};

/// Opens the dialog in `window`.
pub fn open(app: Option<Entity<EasyStudy>>, ws: Option<Entity<Workspace>>, window: &mut Window, cx: &mut App) -> Entity<SettingsView> {
    let view = cx.new(|cx| SettingsView::new(app, ws, cx));
    let shown = view.clone();
    // The web's .settings-dialog: 760 wide, its own head (설정, ×) over the list and the sections.
    window.open_dialog(cx, move |d, _, _| d.close_button(false).p_0().w(px(760.)).child(shown.clone()));
    view
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Display,
    Study,
    Recording,
    Desktop,
    About,
}

pub struct SettingsView {
    /// The app (None in the UI tests, which have the workspace alone: 화면 and 데스크톱 앱 then show little).
    app: Option<WeakEntity<EasyStudy>>,
    ws: Option<WeakEntity<Workspace>>,
    /// The section the list shows as current: the one chosen, then the one scrolled to (the web's onScroll).
    pub section: Section,
    /// A section chosen in the list, brought to the top at the next frame.
    jump: Option<Section>,
    scroll: ScrollHandle,
    /// The access code, once 보기 was clicked (read from the library's .auth.json then).
    code: Option<String>,
    /// 녹음's speech-recognition settings (made when the section is first shown).
    pub asr: Option<Entity<crate::asr_settings::AsrPanel>>,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    /// `connection`: the app's workspace (the app itself is being updated while this is made: it is not read here).
    pub fn new(app: Option<Entity<EasyStudy>>, connection: Option<Entity<Workspace>>, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        if let Some(app) = &app {
            subs.push(cx.observe(app, |_, _, cx| cx.notify()));
        }
        if let Some(ws) = &connection {
            subs.push(cx.observe(ws, |_, _, cx| cx.notify()));
        }
        SettingsView {
            app: app.map(|a| a.downgrade()),
            ws: connection.map(|w| w.downgrade()),
            section: Section::Display,
            jump: None,
            scroll: ScrollHandle::new(),
            code: None,
            asr: None,
            _subs: subs,
        }
    }

    /// The sections, in the list's order (녹음 needs a connection's workspace, 데스크톱 앱 the app: the UI tests have
    /// the workspace alone).
    fn sections(&self) -> Vec<Section> {
        let mut all = vec![Section::Display, Section::Study];
        if self.ws.is_some() {
            all.push(Section::Recording);
        }
        if self.app.is_some() {
            all.push(Section::Desktop);
        }
        all.push(Section::About);
        all
    }

    /// Scrolls to `section` (the list, or the app menu while the dialog is open).
    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.jump = Some(section);
        cx.notify();
    }

    /// The list follows the scrolling: the last section whose title is near the top (the last one at the very end).
    fn follow_scroll(&mut self) {
        let sections = self.sections();
        let (top, offset, max) = (self.scroll.bounds().top(), self.scroll.offset().y, self.scroll.max_offset().y);
        if max > px(0.) && -offset >= max - px(2.) {
            self.section = *sections.last().unwrap();
            return;
        }
        let mut current = sections[0];
        for (i, s) in sections.iter().enumerate() {
            // (A child's bounds are where it would be unscrolled.)
            if self.scroll.bounds_for_item(i).is_some_and(|b| b.top() + offset - top <= px(48.)) {
                current = *s;
            }
        }
        self.section = current;
    }

    fn app(&self) -> Option<Entity<EasyStudy>> {
        self.app.as_ref()?.upgrade()
    }

    fn ws(&self) -> Option<Entity<Workspace>> {
        self.ws.as_ref()?.upgrade()
    }

    fn copy(text: String, window: &mut Window, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(Notification::success(es_i18n::msg().settings.copied), cx);
    }

    /// The switch or 접속 코드 새로 만들기: at once when this computer's server does not run, else after the question
    /// (the server restarts; the dialog closes with the connection).
    fn change_share(&mut self, share: Option<bool>, reset_code: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.app() else { return };
        if app.read(cx).local.is_none() {
            app.update(cx, |a, _| a.set_share(share, reset_code));
            cx.notify();
            return;
        }
        let m = &es_i18n::msg().settings;
        let app = app.downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app = app.clone();
            alert
                .title(m.restart_title)
                .description(m.restart_message)
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(m.restart)
                .ok_variant(ButtonVariant::Primary)
                .on_ok(move |_, window, cx| {
                    window.close_all_dialogs(cx);
                    let _ = app.update(cx, |a, cx| a.restart_local(share, reset_code, window, cx));
                    true
                })
        });
    }

    /// The web's .settings-nav: a gray column at the left edge, the current section in the accent's soft color.
    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().settings;
        let t = crate::palette::tokens(cx);
        let title = |s: Section| match s {
            Section::Display => ("settings-display", m.display),
            Section::Study => ("settings-study", m.study),
            Section::Recording => ("settings-recording", m.recording),
            Section::Desktop => ("settings-desktop", m.desktop),
            Section::About => ("settings-about", m.about),
        };
        v_flex()
            .flex_none()
            .w(px(160.))
            .h_full()
            .gap(px(2.))
            .px(px(8.))
            .py(px(12.))
            .border_r_1()
            .border_color(t.border)
            .bg(t.surface_2)
            .children(self.sections().into_iter().map(|section| {
                let (id, label) = title(section);
                let on = self.section == section;
                let hover = t.surface_3;
                div()
                    .id(id)
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .text_size(px(13.5))
                    .cursor(CursorStyle::PointingHand)
                    .when(on, |d| d.bg(t.accent_soft).text_color(t.accent).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |d| d.text_color(t.text_2).hover(move |s| s.bg(hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx)))
            }))
    }

    /// 녹음: the speech-recognition settings of the connected server (kept on this device), and the notice before the
    /// first recording shown again.
    fn recording(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::asr_settings::{AsrPanel, AsrPanelEvent};
        use es_core::recording::settings::StoredRecordingSettings;
        let m = &es_i18n::msg().settings;
        let Some(ws) = self.ws() else { return div().into_any_element() };
        let asr = match &self.asr {
            Some(asr) => asr.clone(),
            None => {
                let (client, stored) = {
                    let w = ws.read(cx);
                    (w.client.clone(), w.ui.layout().recording.as_ref().map(StoredRecordingSettings::parse).unwrap_or_default())
                };
                let asr = cx.new(|cx| AsrPanel::new(client, stored, cx));
                self._subs.push(cx.observe(&asr, |_, _, cx| cx.notify()));
                let weak = ws.downgrade();
                self._subs.push(cx.subscribe(&asr, move |_, _, AsrPanelEvent::Changed(settings), cx| {
                    let _ = weak.update(cx, |w, cx| w.store_recording_settings(settings, cx));
                }));
                self.asr = Some(asr.clone());
                asr
            }
        };
        let notice = asr.read(cx).render_notice(cx);
        let weak = ws.downgrade();
        v_flex()
            .gap_3()
            .child(heading(m.recording, cx))
            .children(notice)
            .child(asr)
            .child(
                h_flex().child(Button::new("settings-recording-notice").small().ghost().label(m.show_notice_again).on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |w, _| {
                        w.ui.layout_mut().recording_consent = false;
                        w.ui.save();
                    });
                    window.push_notification(Notification::success(es_i18n::msg().settings.notice_reset), cx);
                })),
            )
            .into_any_element()
    }

    fn display(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().settings;
        let Some(app) = self.app() else { return hint(m.language_hint, cx).into_any_element() };
        let current = app.read(cx).config.theme();
        let t = crate::palette::tokens(cx);
        // The web's .segmented: one bordered row, the chosen one filled with the accent.
        let choices = [(m.theme_system, Theme::System, "settings-theme-system"), (m.theme_light, Theme::Light, "settings-theme-light"), (m.theme_dark, Theme::Dark, "settings-theme-dark")];
        let last = choices.len() - 1;
        let segmented = h_flex().flex_none().children(choices.into_iter().enumerate().map(|(i, (label, theme, id))| {
            let app = app.downgrade();
            let on = current == theme;
            let hover = t.surface_2;
            h_flex()
                .id(id)
                .h(px(34.))
                .px(px(14.))
                .border_1()
                .border_color(if on { t.accent } else { t.border_strong })
                .when(i > 0, |b| b.ml(px(-1.)))
                .when(i == 0, |b| b.rounded_l(px(8.)))
                .when(i == last, |b| b.rounded_r(px(8.)))
                .bg(if on { t.accent } else { t.surface })
                .text_size(px(14.))
                .text_color(if on { t.accent_contrast } else { t.text })
                .when(on, |b| b.font_weight(FontWeight::MEDIUM))
                .when(!on, |b| b.cursor(CursorStyle::PointingHand).hover(move |s| s.bg(hover)))
                .child(label)
                .on_click(move |_, window, cx| {
                    let _ = app.update(cx, |a, cx| a.set_theme(theme, window, cx));
                })
        }));
        v_flex()
            .gap(px(14.))
            .child(heading(m.display, cx))
            .child(h_flex().gap(px(12.)).child(label(m.theme, cx)).child(segmented))
            .child(hint(m.theme_hint, cx))
            .child(hint(m.language_hint, cx))
            .into_any_element()
    }

    fn study(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().settings;
        let ws = self.ws();
        let picker = match &ws {
            None => hint(m.llm_offline, cx).into_any_element(),
            Some(ws) => {
                let (providers, choice) = {
                    let w = ws.read(cx);
                    (w.health.providers.clone(), w.llm_choice())
                };
                let target = ws.downgrade();
                let on_change: crate::llm::OnChoice = Rc::new(move |choice, _, cx| {
                    let _ = target.update(cx, |w, cx| w.set_choice(choice, cx));
                });
                crate::llm::provider_picker("settings-llm", Some(&providers), choice.as_ref(), on_change, cx)
            }
        };
        let mut body = v_flex().gap(px(18.)).child(heading(m.study, cx)).child(field(m.llm, Some(m.llm_hint), picker, cx));
        if let Some(ws) = &ws {
            let (neighbors, memos, markers) = {
                let layout = ws.read(cx).ui.layout();
                (layout.neighbors.unwrap_or(crate::chat::DEFAULT_NEIGHBORS), layout.memos_to_tutor.unwrap_or(true), layout.question_markers.unwrap_or(true))
            };
            // The web's <select>: the choice, a caret, the four counts in its menu.
            let named = |n: u32| if n == 0 { m.neighbors_none.to_string() } else { (m.neighbors_count)(n) };
            let target = ws.downgrade();
            let select = Button::new("settings-neighbors").outline().label(named(neighbors)).dropdown_caret(true).min_w(px(160.)).dropdown_menu(
                move |menu: PopupMenu, _, _| {
                    (0..=3u32).fold(menu, |menu, n| {
                        let target = target.clone();
                        menu.item(PopupMenuItem::new(named(n)).checked(neighbors == n).on_click(move |_, _, cx| {
                            let _ = target.update(cx, |w, cx| w.set_neighbors(n, cx));
                        }))
                    })
                },
            );
            let target = ws.downgrade();
            let memos = Checkbox::new("settings-memos-to-tutor").label(m.memos_to_tutor).checked(memos).on_click(move |on: &bool, _, cx| {
                let on = *on;
                let _ = target.update(cx, |w, cx| w.set_memos_to_tutor(on, cx));
            });
            let target = ws.downgrade();
            let markers = Checkbox::new("settings-question-markers").label(m.question_markers).checked(markers).on_click(move |on: &bool, _, cx| {
                let on = *on;
                let _ = target.update(cx, |w, cx| w.set_question_markers(on, cx));
            });
            body = body
                .child(v_flex().gap(px(8.)).child(h_flex().gap(px(12.)).child(label(m.neighbors, cx)).child(select)).child(hint(m.neighbors_hint, cx)))
                .child(field(m.annotations, Some(m.memos_to_tutor_hint), memos, cx))
                .child(v_flex().gap_1().child(markers).child(hint(m.question_markers_hint, cx)));
        }
        body.into_any_element()
    }

    fn desktop(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().settings;
        let theme = cx.theme().clone();
        let Some(app) = self.app() else { return div().into_any_element() };
        let remote = self.ws().and_then(|w| w.read(cx).remote.clone());
        let (auto, share, running_shared, urls, library) = {
            let a = app.read(cx);
            let library = a.local.as_ref().map(|s| s.library.clone()).unwrap_or_else(|| config::library(&a.dirs, &a.config).path);
            (!a.config.mode.is_empty(), a.config.share, a.local_url.as_ref().is_some_and(|(_, shared)| *shared), a.share_urls.clone(), library)
        };
        let place = match &remote {
            Some(origin) => (m.connected_remote)(origin.trim_end_matches('/')),
            None => m.connected_local.to_string(),
        };
        let startup = {
            let app = app.downgrade();
            let radio = |id: &'static str, label: &'static str, on: bool| {
                let app = app.clone();
                Radio::new(id).label(label).checked(auto == on).on_click(move |_, _, cx| {
                    let _ = app.update(cx, |a, cx| a.set_startup(on, cx));
                })
            };
            v_flex().gap_1p5().child(radio("settings-startup-auto", m.startup_auto, true)).child(radio("settings-startup-ask", m.startup_ask, false))
        };
        let connection = v_flex()
            .gap_2()
            .child(div().text_sm().child(place))
            .child(startup)
            .child(Button::new("settings-change-connection").small().outline().label(m.change_connection).on_click(|_, window, cx| {
                window.close_all_dialogs(cx);
                window.dispatch_action(Box::new(ChangeConnection), cx);
            }));
        let mut body = v_flex().gap_5().child(heading(m.desktop, cx)).child(field(m.connection, None, connection, cx));
        if remote.is_none() {
            let mut sharing = v_flex()
                .gap_2()
                .child(Checkbox::new("settings-share").label(m.share_allow).checked(share).on_click(cx.listener(|this, on: &bool, window, cx| this.change_share(Some(*on), false, window, cx))))
                .child(hint(m.share_about, cx));
            if share && !running_shared {
                sharing = sharing.child(hint(m.share_restart_for_addresses, cx));
            }
            if running_shared {
                let addresses: Vec<AnyElement> = if urls.is_empty() {
                    vec![hint(m.share_no_addresses, cx).into_any_element()]
                } else {
                    urls.iter()
                        .enumerate()
                        .map(|(i, url)| {
                            let copied = url.clone();
                            h_flex()
                                .gap_2()
                                .child(div().text_sm().font_family(theme.mono_font_family.clone()).child(url.clone()))
                                .child(Button::new(("settings-copy-url", i)).xsmall().ghost().icon(gpui_kit::assets::IconName::Copy).on_click(move |_, window, cx| Self::copy(copied.clone(), window, cx)))
                                .into_any_element()
                        })
                        .collect()
                };
                let code = match &self.code {
                    Some(code) => {
                        let copied = code.clone();
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().font_family(theme.mono_font_family.clone()).child(code.clone()))
                            .child(Button::new("settings-copy-code").xsmall().ghost().icon(gpui_kit::assets::IconName::Copy).on_click(move |_, window, cx| Self::copy(copied.clone(), window, cx)))
                            .into_any_element()
                    }
                    None => Button::new("settings-show-code")
                        .xsmall()
                        .outline()
                        .label(m.share_show_code)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.code = server::access_code(&library);
                            cx.notify();
                        }))
                        .into_any_element(),
                };
                sharing = sharing
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(m.share_addresses))
                    .children(addresses)
                    .child(h_flex().gap_2().items_center().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(m.share_code)).child(code))
                    .child(
                        Button::new("settings-reset-code")
                            .small()
                            .outline()
                            .label(m.share_reset_code)
                            .on_click(cx.listener(|this, _, window, cx| this.change_share(None, true, window, cx))),
                    );
            }
            sharing = sharing.child(hint(m.share_hint, cx));
            body = body.child(field(m.share_title, None, sharing, cx));
        }
        body.into_any_element()
    }

    fn about(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().settings;
        let theme = cx.theme().clone();
        let app = self.app();
        let (server_version, local_library) = {
            let ws = self.ws();
            let ws = ws.as_ref().map(|w| w.read(cx));
            let version = ws.map(|w| w.health.version.clone().unwrap_or_else(|| m.unknown.to_string()));
            let local = ws.is_some_and(|w| w.remote.is_none());
            let library = app.as_ref().filter(|_| local).map(|a| {
                let a = a.read(cx);
                config::library(&a.dirs, &a.config).path
            });
            (version, library)
        };
        let row = |label: &'static str, value: AnyElement| h_flex().gap_3().child(div().w(px(110.)).text_sm().text_color(theme.muted_foreground).child(label)).child(value);
        let mut versions = v_flex().gap_1p5().child(row(m.app_version, div().text_sm().child(VERSION).into_any_element()));
        if let Some(version) = server_version {
            versions = versions.child(row(m.server_version, div().text_sm().child(version).into_any_element()));
        }
        if let (Some(library), Some(app)) = (local_library, app) {
            let shown = library.display().to_string();
            let app = app.downgrade();
            versions = versions.child(row(
                m.library_folder,
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(div().min_w_0().truncate().text_sm().child(shown.clone()))
                    .child(Button::new("settings-copy-library").xsmall().ghost().icon(gpui_kit::assets::IconName::Copy).on_click(move |_, window, cx| Self::copy(shown.clone(), window, cx)))
                    .child(Button::new("settings-open-library").xsmall().outline().label(m.open_folder).on_click(move |_, _, cx| {
                        let _ = app.update(cx, |a, cx| a.open_library_folder(cx));
                    }))
                    .into_any_element(),
            ));
        }
        let updates = self.app().map(|app| Self::update_row(app, cx));
        let keys = shortcut_keys();
        let shortcuts = v_flex().gap_1().children(m.keys.iter().zip(keys.iter()).map(|(what, keys)| {
            h_flex()
                .gap_3()
                .text_sm()
                .child(div().w(px(150.)).flex_none().font_family(theme.mono_font_family.clone()).text_color(theme.muted_foreground).child(*keys))
                .child(div().child(*what))
        }));
        v_flex().gap_5().child(heading(m.about, cx)).child(versions).children(updates).child(field(m.shortcuts, Some(m.shortcuts_hint), shortcuts, cx)).into_any_element()
    }

    /// 업데이트: the state, 업데이트 확인, the install or the release page, the automatic checks.
    fn update_row(app: Entity<EasyStudy>, cx: &mut Context<Self>) -> AnyElement {
        use es_update::{Install, Phase};
        let m = &es_i18n::msg().update;
        let theme = cx.theme().clone();
        let u = app.read(cx).updates.read(cx);
        let (enabled, install, phase, status, reason, auto, url, notes) =
            (u.enabled(), u.install, u.phase, u.status(), u.reason, u.auto, u.release_url(), u.notes());
        let updates = app.read(cx).updates.downgrade();
        let mut body = v_flex().gap_2();
        if !enabled {
            body = body.children(reason.map(|r| hint(r, cx)));
            return field(m.title, None, body, cx).into_any_element();
        }
        let busy = matches!(phase, Phase::Checking | Phase::Downloading | Phase::Installing);
        let target = updates.clone();
        let mut buttons = h_flex().gap_2().flex_wrap().child(Button::new("settings-update-check").small().outline().label(m.check).disabled(busy).on_click(move |_, _, cx| {
            let _ = target.update(cx, |u, cx| u.check(es_update::How::Manual, cx));
        }));
        if matches!(phase, Phase::Available | Phase::Downloaded) {
            let app = app.downgrade();
            let label = if install == Install::InApp { m.install_restart } else { m.open_download };
            buttons = buttons.child(Button::new("settings-update-install").small().primary().label(label).on_click(move |_, window, cx| {
                let _ = app.update(cx, |a, cx| a.install_update(window, cx));
            }));
        } else if phase == Phase::Error || install != Install::InApp {
            buttons = buttons.child(Button::new("settings-update-page").small().ghost().label(m.open_download).on_click(move |_, _, cx| cx.open_url(&url)));
        }
        body = body.child(div().text_sm().child(status));
        if let Some(notes) = notes.filter(|_| matches!(phase, Phase::Available | Phase::Downloaded)) {
            body = body.child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_xs()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(m.release_notes))
                    .child(div().text_color(theme.muted_foreground).child(notes)),
            );
        }
        body = body.child(buttons).children(reason.map(|r| hint(r, cx)));
        let target = updates;
        body = body.child(Checkbox::new("settings-update-auto").label(m.auto_check).checked(auto).on_click(move |on: &bool, _, cx| {
            let on = *on;
            let _ = target.update(cx, |u, cx| u.set_auto(on, cx));
        }));
        field(m.title, None, body, cx).into_any_element()
    }
}

/// The keys of es_i18n Settings::keys, in the same order.
fn shortcut_keys() -> [&'static str; 14] {
    let common = ["↓ · J · PageDown", "↑ · K · PageUp", "Home · End", "/", "Enter"];
    let rest = if cfg!(target_os = "macos") {
        ["⇧Enter", "⌘= · ⌘- · ⌘0", "Esc", "⌘Z", "⇧⌘Z", "Delete", "⌘K", "⌘,", "⇧⌘K"]
    } else {
        ["Shift+Enter", "Ctrl+= · Ctrl+- · Ctrl+0", "Esc", "Ctrl+Z", "Ctrl+Y", "Delete", "Ctrl+K", "Ctrl+,", "Ctrl+Shift+K"]
    };
    let mut all = [""; 14];
    all[..5].copy_from_slice(&common);
    all[5..].copy_from_slice(&rest);
    all
}

/// A setting: its name, what it does, the control.
fn field(name: &'static str, about: Option<&'static str>, control: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex().gap(px(8.)).child(label(name, cx)).child(control).children(about.map(|a| hint(a, cx)))
}

/// A setting's name (the web's .settings-label).
fn label(text: &'static str, cx: &App) -> Div {
    div().flex_none().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(crate::palette::tokens(cx).text_2).child(text)
}

/// A section's title (the web's .settings-section-title: an h3 of 15 px).
fn heading(text: &'static str, cx: &App) -> Div {
    div().text_size(px(15.)).font_weight(FontWeight::BOLD).text_color(crate::palette::tokens(cx).text).child(text)
}

fn hint(text: &'static str, cx: &App) -> Div {
    div().text_size(px(12.5)).line_height(px(19.)).text_color(crate::palette::tokens(cx).muted).child(text)
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.sections();
        match self.jump.take() {
            Some(section) => {
                if let Some(i) = sections.iter().position(|s| *s == section) {
                    self.scroll.scroll_to_top_of_item(i);
                }
            }
            None => self.follow_scroll(),
        }
        let t = crate::palette::tokens(cx);
        let last = sections.len() - 1;
        let blocks: Vec<AnyElement> = sections
            .iter()
            .enumerate()
            .map(|(i, section)| {
                let content = match section {
                    Section::Display => self.display(cx),
                    Section::Study => self.study(cx),
                    Section::Recording => self.recording(cx),
                    Section::Desktop => self.desktop(cx),
                    Section::About => self.about(cx),
                };
                // .settings-section: 18 px above, 20 below, a line between.
                div().pt(px(18.)).pb(px(20.)).when(i < last, |d| d.border_b_1().border_color(t.border)).child(content).into_any_element()
            })
            .collect();
        // The web's height: min(680 px, the window less 48).
        let height = (f32::from(window.viewport_size().height) - 48.).clamp(320., 680.);
        let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
        v_flex()
            .h(px(height))
            .child(
                // .settings-head: 설정 and its × (Esc closes it too).
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .pt(px(10.))
                    .pb(px(10.))
                    .pl(px(20.))
                    .pr(px(12.))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::BOLD).child(es_i18n::msg().settings.title))
                    .child(
                        h_flex()
                            .id("settings-close")
                            .flex_none()
                            .justify_center()
                            .size(px(30.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface)
                            .text_color(t.text)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                            .child(Icon::new(IconName::Close).size(px(16.)))
                            .tooltip(crate::notes::ui::tip(es_i18n::msg().settings.close_title))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
            .child(
                h_flex().flex_1().min_h_0().items_start().child(self.nav(cx)).child(
                    div()
                        .id("settings-content")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px(px(24.))
                        .pb(px(24.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                        .children(blocks),
                ),
            )
            .rounded_b(px(14.))
    }
}
