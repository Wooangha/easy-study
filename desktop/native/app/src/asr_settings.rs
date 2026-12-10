//! The 녹음 tab's speech recognition (web/src/components/recording/AsrSettings.tsx and hooks/useAsrStatus.ts; DESIGN
//! §22): the server's engine and models, asked when the panel is made and every second while a model downloads; the
//! notice above the recordings (an engine problem, or the model to download with its progress); and the settings of
//! this device for new recordings — the model (its state and size, 지우기 after a question), the lecture language,
//! live transcription. A change is told to the workspace (AsrPanelEvent), which stores it. What is shown comes from
//! es_core::recording::labels.

use std::sync::Arc;
use std::time::Duration;

use es_api::Client;
use es_core::recording::labels::{
    AccelerationLabel, AsrNotice, AsrProblem, ModelHint, ModelOptionLabel, ModelState, RECORDING_LANGUAGES, acceleration_label, asr_notice,
    effective_model, format_size, model_hint, model_option_label,
};
use es_core::recording::settings::{SettingsPatch, StoredRecordingSettings};
use es_core::types::{AsrModelInfo, AsrStatus, RecordingLanguage};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// How often the status is asked while a model downloads (useAsrStatus DOWNLOAD_POLL_MS).
const DOWNLOAD_POLL: Duration = Duration::from_secs(1);

pub enum AsrPanelEvent {
    /// The student changed a setting: the settings to store.
    Changed(StoredRecordingSettings),
}

pub struct AsrPanel {
    client: Arc<Client>,
    /// Itself, for the notice's button (the notice is drawn by the tab).
    this: WeakEntity<Self>,
    stored: StoredRecordingSettings,
    status: Option<AsrStatus>,
    /// Why the last look at the status failed (said while there is no status).
    error: Option<String>,
    /// The model being downloaded or removed: its request is on its way.
    pending: Option<String>,
    /// The number of the last request, and of the one whose answer is shown: an older answer that comes late is dropped.
    asked: u64,
    shown: u64,
    poll: Option<Task<()>>,
}

impl EventEmitter<AsrPanelEvent> for AsrPanel {}

impl AsrPanel {
    pub fn new(client: Arc<Client>, stored: StoredRecordingSettings, cx: &mut Context<Self>) -> Self {
        let mut this =
            AsrPanel { client, this: cx.weak_entity(), stored, status: None, error: None, pending: None, asked: 0, shown: 0, poll: None };
        this.refresh(cx);
        this
    }

    /// The server's engine and models, once known.
    pub fn status(&self) -> Option<&AsrStatus> {
        self.status.as_ref()
    }

    /// The settings as stored, when they changed elsewhere (no event).
    pub fn set_stored(&mut self, stored: StoredRecordingSettings, cx: &mut Context<Self>) {
        if self.stored != stored {
            self.stored = stored;
            cx.notify();
        }
    }

    /// Asks the server again (and then every DOWNLOAD_POLL while a model downloads).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (client, asked) = self.ask();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.asr_status() }).await;
            let _ = this.update(cx, |this, cx| this.take(asked, result, cx));
        })
        .detach();
    }

    fn ask(&mut self) -> (Arc<Client>, u64) {
        self.asked += 1;
        (self.client.clone(), self.asked)
    }

    /// An answer: the status is kept when asking failed.
    fn take(&mut self, asked: u64, result: es_api::Result<AsrStatus>, cx: &mut Context<Self>) {
        if asked < self.shown {
            return;
        }
        self.shown = asked;
        match result {
            Ok(status) => {
                self.status = Some(status);
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        self.follow(cx);
        cx.notify();
    }

    fn downloading(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.models.iter().any(|m| m.downloading.is_some()))
    }

    /// Asks every DOWNLOAD_POLL while a model downloads.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.poll.is_some() || !self.downloading() {
            return;
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DOWNLOAD_POLL).await;
                let Ok((client, asked)) = this.update(cx, |this, _| this.ask()) else { return };
                let result = cx.background_executor().spawn(async move { client.asr_status() }).await;
                let go_on = this.update(cx, |this, cx| {
                    this.take(asked, result, cx);
                    let go_on = this.downloading();
                    if !go_on {
                        this.poll = None;
                    }
                    go_on
                });
                if !go_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    // ---- the settings -----------------------------------------------------------------------------------------

    fn change(&mut self, patch: SettingsPatch, cx: &mut Context<Self>) {
        let next = self.stored.apply(&patch);
        if next == self.stored {
            return;
        }
        self.stored = next.clone();
        cx.emit(AsrPanelEvent::Changed(next));
        cx.notify();
    }

    /// A model picked in the list (the one shown already changes nothing, as a select would).
    fn pick_model(&mut self, id: String, cx: &mut Context<Self>) {
        let shown = effective_model(self.status.as_ref(), self.stored.model.as_deref()).is_some_and(|m| m.id == id);
        if !shown {
            self.change(SettingsPatch { model: Some(Some(id)), ..Default::default() }, cx);
        }
    }

    fn pick_language(&mut self, language: RecordingLanguage, cx: &mut Context<Self>) {
        if self.stored.resolve(es_i18n::lang().id()).language != language {
            self.change(SettingsPatch { language: Some(language), ..Default::default() }, cx);
        }
    }

    // ---- the models -------------------------------------------------------------------------------------------

    /// 내려받기: the server starts the download (its progress is in the status, followed from then on).
    fn download(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.clone());
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.download_asr_model(&id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = None;
                if let Err(e) = result {
                    let text = (es_i18n::msg().recording.asr_settings.model_download_failed)(&e.to_string());
                    window.push_notification(Notification::error(text), cx);
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "<model> 지우기": after a question.
    fn confirm_remove(&mut self, model: AsrModelInfo, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let c = &es_i18n::msg().recording.asr_settings.remove_confirm;
            let (panel, id) = (panel.clone(), model.id.clone());
            alert
                .title((c.title)(&model.label))
                .description((c.message)(&format_size(model.size_bytes as f64)))
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(c.confirm_label)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let id = id.clone();
                    let _ = panel.update(cx, |this, cx| this.remove(id, window, cx));
                    true
                })
        });
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.clone());
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.delete_asr_model(&id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = None;
                let t = &es_i18n::msg().recording.asr_settings;
                let toast = match result {
                    Ok(()) => Notification::success(t.model_removed),
                    Err(e) => Notification::error((t.model_remove_failed)(&e.to_string())),
                };
                window.push_notification(toast, cx);
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---- the notice -------------------------------------------------------------------------------------------

    /// Above the recordings, whether the settings are open or not (AsrNotice): an engine problem, the model being
    /// downloaded, or the model to download; why the status could not be asked while there is none. None: nothing
    /// to say. (The tab observes the panel to draw it again.)
    pub fn render_notice(&self, cx: &App) -> Option<AnyElement> {
        let m = es_i18n::msg();
        let t = &m.recording.asr_settings;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let line = |icon: IconName, text: AnyElement| {
            h_flex().items_start().gap_1p5().child(Icon::new(icon).small().flex_none().mt_0p5()).child(div().flex_1().min_w_0().child(text))
        };
        let Some(status) = &self.status else {
            let error = self.error.as_ref()?;
            let text = (t.status_failed)(error).into_any_element();
            return Some(line(IconName::TriangleAlert, text).id("asr-notice").text_sm().text_color(theme.danger).into_any_element());
        };
        let notice = asr_notice(status, self.stored.model.as_deref())?;
        let frame = |warn: bool| {
            let frame = v_flex().id("asr-notice").gap_1p5().px_3().py_2().rounded_md().text_sm();
            if warn {
                frame.bg(theme.warning.opacity(0.14)).text_color(theme.warning)
            } else {
                frame.bg(theme.primary.opacity(0.08)).border_1().border_color(theme.primary.opacity(0.3))
            }
        };
        let hint = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let element = match notice {
            AsrNotice::Problem(problem) => {
                let text = match problem {
                    AsrProblem::Engine(reason) => reason.unwrap_or_else(|| m.recording.asr.engine_missing.into()),
                    AsrProblem::NoModel => m.recording.asr.no_model.into(),
                };
                frame(true).child(line(IconName::TriangleAlert, text.into_any_element())).child(hint(t.problem_hint))
            }
            AsrNotice::Downloading { label, received, total, fraction } => frame(false)
                .child(line(IconName::Download, rich((t.downloading_model)(&received, &total), &label).into_any_element()))
                .child(Progress::new("asr-download-progress").value((fraction * 100.) as f32))
                .child(hint(t.downloading_hint)),
            AsrNotice::NeedsModel { id, label, size, error } => {
                let again = error.is_some();
                let panel = self.this.clone();
                let download = Button::new("asr-download")
                    .small()
                    .primary()
                    .icon(IconName::Download)
                    .label(format!("{} ({size})", if again { t.download_again } else { t.download }))
                    .disabled(self.pending.is_some())
                    .on_click(move |_, window, cx| {
                        let id = id.clone();
                        let _ = panel.update(cx, |this, cx| this.download(id, window, cx));
                    });
                frame(again)
                    .child(div().child(rich((t.needs_model)(&size), &label)))
                    .when_some(error, |f, e| {
                        f.child(
                            h_flex()
                                .items_start()
                                .gap_1p5()
                                .text_xs()
                                .child(Icon::new(IconName::TriangleAlert).xsmall().flex_none().mt_0p5())
                                .child(div().flex_1().min_w_0().child((t.last_download_failed)(&e))),
                        )
                    })
                    .child(h_flex().flex_wrap().items_center().gap_2().child(download).child(hint(t.model_stays_local)))
            }
        };
        Some(element.into_any_element())
    }
}

/// An option of the model list: "turbo · 574 MB · 설치됨 · 추천".
fn option_text(o: &ModelOptionLabel) -> String {
    let t = &es_i18n::msg().recording.asr_settings;
    let state = match o.state {
        ModelState::Installed => t.installed,
        ModelState::Downloading => t.downloading,
        ModelState::DownloadFailed => t.download_failed,
        ModelState::NeedsDownload => t.needs_download,
    };
    let mut parts = vec![o.label.as_str(), o.size.as_str(), state];
    if o.recommended {
        parts.push(t.recommended);
    }
    parts.join(" · ")
}

/// The name of a lecture language (recording.languages.*).
pub fn language_text(language: RecordingLanguage) -> &'static str {
    let m = &es_i18n::msg().recording.languages;
    match language {
        RecordingLanguage::Ko => m.ko,
        RecordingLanguage::En => m.en,
        RecordingLanguage::Auto => m.auto,
    }
}

/// A sentence with a name in bold inside (the web's `rich`): the pieces around it, and the name.
fn rich((before, after): (String, String), bold: &str) -> StyledText {
    let range = before.len()..before.len() + bold.len();
    StyledText::new(format!("{before}{bold}{after}"))
        .with_highlights([(range, HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() })])
}

/// The settings of this device for new recordings (AsrSettings), shown when the tab's 설정 is open.
impl Render for AsrPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let t = &m.recording.asr_settings;
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let status = self.status.as_ref();
        let chosen = self.stored.model.as_deref();
        let model = effective_model(status, chosen);
        let settings = self.stored.resolve(es_i18n::lang().id());
        let busy = self.pending.is_some();
        let row = |label: &'static str| {
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().min_w(px(92.)).font_weight(FontWeight::SEMIBOLD).text_color(muted).child(label))
        };

        let model_picker = match status {
            None => Button::new("asr-model").small().outline().label(m.main.loading).dropdown_caret(true).disabled(true).into_any_element(),
            Some(status) => {
                let (models, current) = (status.models.clone(), model.map(|x| x.id.clone()));
                let panel = cx.weak_entity();
                Button::new("asr-model")
                    .small()
                    .outline()
                    .label(model.map(|x| option_text(&model_option_label(x))).unwrap_or_default())
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                        models.iter().fold(menu, |menu, x| {
                            let (panel, id) = (panel.clone(), x.id.clone());
                            menu.item(
                                PopupMenuItem::new(option_text(&model_option_label(x)))
                                    .checked(current.as_deref() == Some(x.id.as_str()))
                                    .on_click(move |_, _, cx| {
                                        let _ = panel.update(cx, |this, cx| this.pick_model(id.clone(), cx));
                                    }),
                            )
                        })
                    })
                    .into_any_element()
            }
        };
        let model_hint = status.and_then(|s| model_hint(s, chosen)).map(|h| {
            let (parts, label) = match &h {
                ModelHint::Cpu { label, size } => ((t.cpu_hint)(size), label),
                ModelHint::IntegratedGpu { label, size } => ((t.integrated_gpu_hint)(size), label),
            };
            div().text_xs().text_color(muted).child(rich(parts, label))
        });

        let language = settings.language;
        let language_picker = {
            let panel = cx.weak_entity();
            Button::new("asr-language").small().outline().label(language_text(language)).dropdown_caret(true).dropdown_menu(
                move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                    RECORDING_LANGUAGES.iter().fold(menu, |menu, &l| {
                        let panel = panel.clone();
                        menu.item(PopupMenuItem::new(language_text(l)).checked(l == language).on_click(move |_, _, cx| {
                            let _ = panel.update(cx, |this, cx| this.pick_language(l, cx));
                        }))
                    })
                },
            )
        };

        let live = Checkbox::new("asr-live-transcribe")
            .label(t.live_transcribe)
            .checked(settings.live_transcribe)
            .child(div().text_xs().text_color(muted).child(t.live_transcribe_hint))
            .on_click(cx.listener(|this, on: &bool, _, cx| this.change(SettingsPatch { live_transcribe: Some(*on), ..Default::default() }, cx)));

        let foot = status.map(|s| {
            let engine = match (s.engine_available, s.engine_version.as_deref().filter(|v| !v.is_empty())) {
                (false, _) => t.none.to_string(),
                (true, Some(version)) => format!("whisper.cpp {version}"),
                (true, None) => "whisper.cpp".to_string(),
            };
            let (accel, why) = match acceleration_label(s) {
                AccelerationLabel::Metal => (t.accel_metal.to_string(), None),
                AccelerationLabel::Vulkan(Some(gpu)) => (format!("{} · {gpu}", t.accel_vulkan), None),
                AccelerationLabel::Vulkan(None) => (t.accel_vulkan.to_string(), None),
                AccelerationLabel::Cpu => ("CPU".to_string(), None),
                AccelerationLabel::CpuAfterGpuError(e) => (t.cpu_after_gpu_error.to_string(), Some(e)),
            };
            let ffmpeg = if s.ffmpeg_available { t.available } else { t.none };
            let removes: Vec<_> = s
                .models
                .iter()
                .filter(|x| x.installed)
                .map(|x| {
                    let model = x.clone();
                    Button::new(SharedString::from(format!("asr-remove-{}", x.id)))
                        .xsmall()
                        .ghost()
                        .label((t.remove_model)(&x.label))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| this.confirm_remove(model.clone(), window, cx)))
                })
                .collect();
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(muted)
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(format!("{}: {engine} ·", t.engine))
                        .child(
                            div()
                                .id("asr-acceleration")
                                .child(accel)
                                .when_some(why, |d, why| d.tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))),
                        )
                        .child(format!("· {}: {ffmpeg}", t.file_conversion)),
                )
                .children(removes)
        });

        v_flex()
            .id("asr-settings")
            .gap_2()
            .px_3()
            .py_2p5()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .text_sm()
            .child(row(t.model).child(model_picker))
            .children(model_hint)
            .child(row(t.lecture_language).child(language_picker))
            .child(live)
            .children(foot)
            .child(div().text_xs().text_color(muted).child(t.applies_here))
    }
}
