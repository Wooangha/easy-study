//! The live recording in the app's chrome (web/src/components/recording/RecorderBar.tsx; DESIGN §22): the top bar's
//! round microphone, which becomes the running recording (timer, level meter, pause, stop — seen from the library
//! too) in the same place, and the strip under the bar (the live transcript, a recording that was interrupted,
//! microphone problems). What they do (start with the one-time notice, a recording that blocks the start) is here
//! too; the recorder itself is recorder.rs.

use es_core::recording::recorder::{
    BarTrouble, LiveLine, MicProblem, RecordControl, StartRefusal, StoreFailure, TabBadge, record_control, speech_chip, speech_chip_expires_in, strip_view, tab_badge,
};
use es_core::recording::panel::TranscriptMode;
use es_core::recording::settings::StoredRecordingSettings;
use es_core::recording::timeline::{Span, format_clock};
use es_core::recording::uploader::{UploadError, UploaderFatal};
use es_core::types::{CreateLiveRecordingRequest, RecordingInfo};
use gpui_kit::assets::IconName;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::notes::ui;
use crate::palette::tokens;
use crate::recorder::{Notice, RecorderError, RecorderEvent, StartError, store_error_text};
use crate::recordings_panel::{PlayerPrefs, RecordingsPanel, RecordingsPanelEvent};
use crate::state::SideTab;
use crate::workspace::{Screen, Workspace};

/// "1분 5초" and the like.
pub fn span_text(span: Span) -> String {
    let m = &es_i18n::msg().recording.span;
    match span {
        Span::Seconds(s) => (m.seconds)(s),
        Span::Minutes { minutes, seconds } => (m.minutes)(minutes, seconds),
        Span::Hours { hours, minutes } => (m.hours)(hours, minutes),
    }
}

/// Why the uploader gave up, as said in the bar's tooltip and the toasts.
pub fn fatal_text(reason: UploaderFatal) -> String {
    let m = &es_i18n::msg().recording.uploader;
    match reason {
        UploaderFatal::Gone => m.gone.into(),
        UploaderFatal::DataLost { at: Some(at) } => (m.data_lost_at)(at),
        UploaderFatal::DataLost { at: None } => m.data_lost.into(),
        UploaderFatal::ServerAhead { offset } => (m.server_ahead)(offset),
        UploaderFatal::NotLive => m.not_live.into(),
        UploaderFatal::LocalMissing => m.local_missing.into(),
    }
}

pub fn upload_error_text(e: &UploadError) -> String {
    let m = es_i18n::msg();
    match e {
        UploadError::Timeout => m.recording.uploader.timeout.into(),
        UploadError::CannotConnect => m.common.cannot_connect.into(),
        UploadError::Http(h) => h.text(),
        UploadError::OutOfSync => m.recording.uploader.out_of_sync.into(),
        UploadError::Store(e) => store_error_text(e),
        UploadError::Fatal(f) => fatal_text(*f),
    }
}

/// A microphone that could not be opened (es_audio's message).
fn mic_error_text(e: &str) -> String {
    let m = &es_i18n::msg().recording.mic;
    if e == "no input device" { m.not_found.into() } else { (m.failed_detail)(e) }
}

fn mic_problem_text(p: &MicProblem) -> String {
    let m = es_i18n::msg();
    match p {
        MicProblem::Disconnected => m.recording.mic.disconnected.into(),
        MicProblem::Silent => m.recording.mic.silent.into(),
        MicProblem::PausedStoreFailed(StoreFailure::Full) => (m.recording.recorder.paused_store_failed)(m.recording.recorder.storage_full),
        MicProblem::PausedStoreFailed(StoreFailure::Other(e)) => (m.recording.recorder.paused_store_failed)(e),
    }
}

/// A recorder notice as a toast.
fn notice_toast(notice: &Notice) -> Notification {
    let m = &es_i18n::msg().recording.recorder;
    match notice {
        Notice::Saved { title, transcribing: false } => Notification::success((m.saved)(title)),
        Notice::Saved { title, transcribing: true } => Notification::success((m.saved_transcribing)(title)),
        Notice::AllUploaded(title) => Notification::success((m.all_uploaded)(title)),
        Notice::Fatal { title, notice } => {
            let text = match notice.reason {
                UploaderFatal::Gone => (m.gone)(title),
                UploaderFatal::NotLive => (m.not_live)(title),
                UploaderFatal::LocalMissing => (m.local_missing)(title),
                other => (m.cannot_upload)(title, &fatal_text(other)),
            };
            if notice.error { Notification::error(text) } else { Notification::info(text) }
        }
        Notice::StoreFailed(StoreFailure::Full) => Notification::error(m.store_failed_quota),
        Notice::StoreFailed(StoreFailure::Other(e)) => Notification::error((m.store_failed)(e)),
        Notice::StoringAgain => Notification::success(m.storing_again),
        Notice::Backlog(span) => Notification::warning((m.backlog)(&span_text(*span))),
        Notice::LastPartLost(span) => Notification::error((m.last_part_lost)(&span_text(*span))),
    }
}

impl Workspace {
    /// The recorder's news: toasts, and the feeds told what the server said.
    pub(crate) fn on_recorder_event(&mut self, event: &RecorderEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            RecorderEvent::Notice(notice) => window.push_notification(notice_toast(notice), cx),
            RecorderEvent::Info(info) => {
                self.feeds.update(cx, |f, cx| f.update_info(info, cx));
                if let Some(panel) = self.recordings.clone().filter(|p| p.read(cx).doc.id == info.doc_id) {
                    panel.update(cx, |p, cx| p.patch(info, cx));
                }
            }
            RecorderEvent::Changed(doc) => {
                if let Some(panel) = self.recordings.clone().filter(|p| p.read(cx).doc.id == *doc) {
                    panel.update(cx, |p, cx| p.refresh(cx));
                }
                cx.notify();
            }
        }
    }

    /// The strip shows the live recording's transcript: its feed is watched while it is live.
    pub(crate) fn sync_strip_feed(&mut self, cx: &mut Context<Self>) {
        let snap = &self.recorder.read(cx).snapshot;
        let want = snap.is_live().then(|| snap.doc_id.clone().zip(snap.recording_id.clone())).flatten();
        if want == self.strip_feed {
            return;
        }
        let old = std::mem::replace(&mut self.strip_feed, want.clone());
        self.feeds.update(cx, |f, cx| {
            if let Some((doc, rid)) = old {
                f.unwatch(&doc, &rid, cx);
            }
            if let Some((doc, rid)) = want {
                f.watch(&doc, &rid, None, cx);
            }
        });
    }

    /// "최근 N분 포함" on the open lecture's composer while it is recorded with live transcription (its questions carry
    /// the recent speech); it goes after a long pause.
    pub(crate) fn sync_speech_chip(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.clone() else { return };
        let snap = self.recorder.read(cx).snapshot.clone();
        let doc = chat.read(cx).chat.read(cx).doc_id.clone();
        let has_segments = self
            .strip_feed
            .as_ref()
            .filter(|(d, _)| *d == doc)
            .and_then(|(d, rid)| self.feeds.read(cx).snapshot(d, rid))
            .is_some_and(|f| !f.segments.is_empty());
        let now = crate::recorder::now_ms();
        let chip = speech_chip(&snap, &doc, has_segments, now);
        if chat.read(cx).speech != chip {
            chat.update(cx, |c, cx| {
                c.speech = chip;
                cx.notify();
            });
        }
        let expires = chip.and(speech_chip_expires_in(&snap, now));
        match expires {
            Some(ms) if self.speech_expiry.is_none() => {
                self.speech_expiry = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(ms as u64)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.speech_expiry = None;
                        this.sync_speech_chip(cx);
                    });
                }));
            }
            None => self.speech_expiry = None,
            _ => {}
        }
    }

    fn doc_title(&self, doc_id: &str) -> Option<String> {
        self.docs().iter().find(|d| d.id == doc_id).map(|d| d.title.clone())
    }

    /// The 녹음 tab of the open lecture.
    pub fn show_recordings(&mut self, cx: &mut Context<Self>) {
        let layout = self.ui.layout_mut();
        layout.side_tab = SideTab::Recordings;
        layout.side_hidden = false;
        self.ui.save();
        self.sync_recordings_shown(cx);
        cx.notify();
    }

    // ---- the 녹음 tab -------------------------------------------------------------------------------------------

    /// The 녹음 tab of a lecture just opened.
    pub(crate) fn open_recordings(
        &mut self,
        doc: &es_api::DocMeta,
        start: u32,
        viewer: &Entity<crate::viewer::Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_recordings(cx);
        let mode = self.ui.layout().transcript_mode.as_deref().map_or(TranscriptMode::All, |m| TranscriptMode::parse(&serde_json::Value::from(m)));
        let choice = self.llm_choice().map(|c| c.provider);
        let (client, recorder, feeds, uploads, providers) =
            (self.client.clone(), self.recorder.clone(), self.feeds.clone(), self.uploads.clone(), self.health.providers.clone());
        let stored = self.ui.layout().recording.as_ref().map(StoredRecordingSettings::parse).unwrap_or_default();
        let layout = self.ui.layout();
        let prefs = PlayerPrefs {
            cache_dir: self.audio_cache.clone(),
            rate: layout.playback_rate.filter(|r| es_core::recording::rate::is_playback_rate(*r)).unwrap_or(1.),
            follow: layout.follow_slides.unwrap_or(true),
            replay: layout.replay_ink,
        };
        let panel = cx.new(|cx| RecordingsPanel::new(client, doc.clone(), start, recorder, feeds, uploads, providers, choice, mode, stored, prefs, cx));
        let viewer = viewer.downgrade();
        cx.subscribe_in(&panel, window, move |this, _, event: &RecordingsPanelEvent, window, cx| match event {
            RecordingsPanelEvent::GoTo(slide) => {
                let _ = viewer.update(cx, |v, cx| v.go_to(*slide, cx));
            }
            RecordingsPanelEvent::Start => this.start_recording(window, cx),
            RecordingsPanelEvent::FinishElsewhere(info) => this.finish_elsewhere((**info).clone(), false, window, cx),
            RecordingsPanelEvent::Mode(mode) => {
                this.ui.layout_mut().transcript_mode = Some(mode.id().to_string());
                this.ui.save();
            }
            RecordingsPanelEvent::Upload => this.pick_recording_files(window, cx),
            RecordingsPanelEvent::Player(prefs) => {
                let layout = this.ui.layout_mut();
                layout.playback_rate = Some(prefs.rate).filter(|r| *r != 1.);
                layout.follow_slides = Some(prefs.follow).filter(|f| !*f);
                layout.replay_ink = prefs.replay;
                this.ui.save();
            }
            RecordingsPanelEvent::Playhead { head, replay } => {
                let _ = viewer.update(cx, |v, cx| {
                    // The playhead itself redraws nothing (a memo's menu reads it); 그때 필기 재생 does.
                    v.playhead = head.clone();
                    let shown = head.clone().filter(|_| *replay);
                    if v.replay != shown {
                        v.replay = shown;
                        cx.notify();
                    }
                });
            }
            RecordingsPanelEvent::Settings(settings) => {
                this.ui.layout_mut().recording = Some(settings.to_value());
                this.ui.save();
            }
        })
        .detach();
        self.recordings = Some(panel);
        self.sync_recordings_shown(cx);
    }

    /// "녹음 파일 올리기": the files, then their upload to the open lecture with this device's settings.
    fn pick_recording_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.recordings.clone() else { return };
        let (doc_id, title) = {
            let p = panel.read(cx);
            (p.doc.id.clone(), p.doc.title.clone())
        };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let stored = this.ui.layout().recording.as_ref().map(StoredRecordingSettings::parse).unwrap_or_default();
                let settings = stored.resolve(es_i18n::lang().id());
                let settings = es_core::recording::uploads::UploadSettings { language: settings.language, model: settings.model };
                this.uploads.update(cx, |u, cx| u.upload(&doc_id, &title, paths, settings, window, cx));
            });
        })
        .detach();
    }

    /// The speech-recognition settings changed in 설정: kept, and the 녹음 tab shows them.
    pub(crate) fn store_recording_settings(&mut self, settings: &StoredRecordingSettings, cx: &mut Context<Self>) {
        self.ui.layout_mut().recording = Some(settings.to_value());
        self.ui.save();
        if let Some(panel) = &self.recordings {
            panel.update(cx, |p, cx| p.set_asr_stored(settings.clone(), cx));
        }
    }

    /// The lecture is left: its tab stops watching its recording.
    pub(crate) fn close_recordings(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.recordings.take() {
            panel.update(cx, |p, cx| p.release(cx));
        }
    }

    /// The tab knows whether it is shown (it polls its list then).
    pub(crate) fn sync_recordings_shown(&mut self, cx: &mut Context<Self>) {
        let layout = self.ui.layout();
        let shown = !layout.side_hidden && layout.side_tab == SideTab::Recordings;
        if let Some(panel) = &self.recordings {
            panel.update(cx, |p, cx| p.set_shown(shown, cx));
        }
    }

    /// The 녹음 tab's badge: REC while this lecture is being recorded, ⏸ while paused, else the number of recordings.
    pub(crate) fn recordings_badge(&self, cx: &App) -> Option<AnyElement> {
        let panel = self.recordings.as_ref()?.read(cx);
        let count = panel.list.list().map(|l| l.len() as u32);
        let theme = cx.theme();
        Some(match tab_badge(&self.recorder.read(cx).snapshot, &panel.doc.id, count)? {
            TabBadge::Rec => h_flex()
                .id("rec-tab-live")
                .gap_0p5()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.danger)
                .child(div().size(px(6.)).rounded_full().bg(theme.danger))
                .child("REC")
                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.status.recording).build(window, cx))
                .into_any_element(),
            TabBadge::Paused => Icon::new(IconName::Pause).xsmall().text_color(theme.warning).into_any_element(),
            TabBadge::Count(n) => div().text_xs().text_color(theme.muted_foreground).child(n.to_string()).into_any_element(),
        })
    }

    // ---- what the buttons do ----------------------------------------------------------------------------------

    /// The record button: the one-time notice about recording rules first, then the start.
    pub fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Lecture(viewer) = &self.screen else { return };
        let (doc_id, slide) = {
            let v = viewer.read(cx);
            (v.doc.id.clone(), v.focused)
        };
        if self.ui.layout().recording_consent {
            self.begin_recording(doc_id, slide, window, cx);
            return;
        }
        let ws = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let m = &es_i18n::msg().recording.consent;
            let (ws, doc_id) = (ws.clone(), doc_id.clone());
            alert
                .title(m.title)
                .description(m.message)
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(m.confirm_label)
                .on_ok(move |_, window, cx| {
                    let doc_id = doc_id.clone();
                    let _ = ws.update(cx, |this, cx| {
                        this.ui.layout_mut().recording_consent = true;
                        this.ui.save();
                        this.begin_recording(doc_id, slide, window, cx);
                    });
                    true
                })
        });
    }

    fn begin_recording(&mut self, doc_id: String, slide: u32, window: &mut Window, cx: &mut Context<Self>) {
        let stored = self.ui.layout().recording.as_ref().map(StoredRecordingSettings::parse).unwrap_or_default();
        let settings = stored.resolve(es_i18n::lang().id());
        let request = CreateLiveRecordingRequest {
            title: None,
            language: Some(settings.language),
            model: settings.model.clone(),
            live_transcribe: Some(settings.live_transcribe),
        };
        self.rec_busy = true;
        cx.notify();
        let task = self.recorder.update(cx, |r, cx| r.start(&doc_id, Some(slide), request, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rec_busy = false;
                match result {
                    Ok(()) => this.warn_if_not_transcribing(settings.model.clone(), window, cx),
                    Err(e) => this.start_failed(e, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_failed(&mut self, e: StartError, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().recording.recorder;
        let text = match e {
            StartError::Refused(StartRefusal::StillSaving) => m.still_saving.to_string(),
            StartError::Refused(StartRefusal::AlreadyRecording) => m.already_recording.to_string(),
            StartError::Mic(e) => mic_error_text(&e),
            StartError::Busy(info) if !self.recorder.read(cx).recorded_here(&info.id) => {
                // A recording whose device is gone (another computer, an app that was removed): it can be ended here.
                self.finish_elsewhere(*info, true, window, cx);
                return;
            }
            StartError::Busy(_) => m.busy.to_string(),
            StartError::Failed(e) => (m.start_failed)(&e),
            StartError::CannotStore(e) => (m.cannot_store)(&e),
            StartError::CannotContinue => m.cannot_continue.to_string(),
        };
        window.push_notification(Notification::error(text), cx);
    }

    /// Right after a start: say so when the recording cannot be transcribed yet (engine or model missing).
    fn warn_if_not_transcribing(&mut self, model: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(status) = cx.background_executor().spawn(async move { client.asr_status() }).await else { return };
            // The model the server records with: the chosen one, else its recommended one.
            let model = es_core::recording::labels::effective_model(Some(&status), model.as_deref()).map(|m| m.id.clone());
            let Some(problem) = es_core::recording::labels::transcription_blocker(&status, model.as_deref()) else { return };
            let m = &es_i18n::msg().recording.asr;
            let text = match problem {
                es_core::recording::labels::TranscriptionBlocker::Engine(reason) => (m.blocked_engine)(reason.as_deref().unwrap_or(m.engine_missing)),
                es_core::recording::labels::TranscriptionBlocker::Model { label, size } => (m.blocked_model)(&label, &size),
            };
            let _ = cx.update(|window, cx| window.push_notification(Notification::info(text), cx));
        })
        .detach();
    }

    /// "녹음 끝내기" of a live recording another device was making: after a confirmation, the server ends it with the
    /// audio it has. `blocking`: asked because it keeps a new recording from starting.
    pub(crate) fn finish_elsewhere(&mut self, info: RecordingInfo, blocking: bool, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().recording.actions.finish_elsewhere;
        let message = (m.message)(&info.title, &format_clock(info.duration_sec));
        let (title, message) =
            if blocking { (m.title_blocking.to_string(), format!("{message} {}", m.blocking_note)) } else { ((m.title)(&info.title), message) };
        let ws = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (ws, info) = (ws.clone(), info.clone());
            alert
                .title(title.clone())
                .description(message.clone())
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(es_i18n::msg().recording.actions.finish_elsewhere.confirm_label)
                .on_ok(move |_, window, cx| {
                    let info = info.clone();
                    let _ = ws.update(cx, |this, cx| {
                        let client = this.client.clone();
                        cx.spawn_in(window, async move |this, cx| {
                            let (doc, rid) = (info.doc_id.clone(), info.id.clone());
                            let result = cx.background_executor().spawn(async move { client.finish_recording_on_server(&doc, &rid) }).await;
                            let _ = this.update_in(cx, |this, window, cx| {
                                let m = &es_i18n::msg().recording.actions;
                                match result {
                                    Ok(next) => {
                                        this.feeds.update(cx, |f, cx| f.update_info(&next, cx));
                                        let text = if blocking { (m.finished_blocking)(&info.title) } else { (m.finished)(&info.title) };
                                        window.push_notification(Notification::success(text), cx);
                                    }
                                    Err(e) => window.push_notification(Notification::error((m.finish_failed)(&e.to_string())), cx),
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    });
                    true
                })
        });
    }

    fn pause_recording(&mut self, cx: &mut Context<Self>) {
        self.recorder.update(cx, |r, cx| r.pause(cx)).detach();
    }

    fn resume_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.recorder.update(cx, |r, cx| r.resume(cx)) {
            let text = match e {
                RecorderError::ResumeStoreFailed => es_i18n::msg().recording.recorder.resume_store_failed.to_string(),
                RecorderError::Mic(e) => mic_error_text(&e),
                RecorderError::ReadFailed(e) => (es_i18n::msg().recording.recorder.read_failed)(&e),
            };
            window.push_notification(Notification::error(text), cx);
        }
    }

    fn stop_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.recorder.update(cx, |r, cx| r.stop(cx));
        cx.spawn_in(window, async move |_, cx| {
            if let Err(RecorderError::ReadFailed(e)) = task.await {
                let m = &es_i18n::msg().recording;
                let text = (m.actions.stop_failed)(&(m.recorder.read_failed)(&e));
                let _ = cx.update(|window, cx| window.push_notification(Notification::error(text), cx));
            }
        })
        .detach();
    }

    fn continue_interrupted(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.rec_busy = true;
        let task = self.recorder.update(cx, |r, cx| r.continue_interrupted(&id, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rec_busy = false;
                if let Err(e) = result {
                    this.start_failed(e, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- the top bar ------------------------------------------------------------------------------------------

    /// The record button, or the running recording in its place (None: no lecture open and nothing recorded).
    pub(crate) fn render_record_control(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &es_i18n::msg().recording.bar;
        let t = tokens(cx);
        let extra = ui::extra(cx);
        let open_doc = self.open_doc_id(cx);
        let recorder = self.recorder.read(cx);
        let snap = &recorder.snapshot;
        let level = recorder.level;
        let busy = self.rec_busy;
        // `.rec-bar.is-starting` / `.is-stopping`: a grey box with what is going on.
        let status = |icon: IconName, text: String| {
            h_flex()
                .flex_none()
                .h(px(30.))
                .gap(px(6.))
                .px(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.border_strong)
                .bg(t.surface_2)
                .text_size(px(13.))
                .text_color(t.text_2)
                .child(Icon::new(icon).size(px(15.)))
                .child(text)
        };
        let element = match record_control(snap, open_doc.as_deref()) {
            RecordControl::Hidden => return None,
            RecordControl::Start => {
                // `.rec-start`: a round bordered mic that turns red under the pointer.
                let (rec, hover_bg, hover_border) = (extra.rec, extra.rec_soft, extra.rec.opacity(0.55));
                h_flex()
                    .id("rec-start")
                    .flex_none()
                    .size(px(30.))
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface)
                    .text_color(t.text_2)
                    .child(Icon::new(IconName::Mic).size(px(16.)))
                    .tooltip(ui::tip(m.start_title))
                    .map(|b| {
                        if busy {
                            b.opacity(0.6)
                        } else {
                            b.cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).border_color(hover_border).text_color(rec))
                                .on_click(cx.listener(|this, _, window, cx| this.start_recording(window, cx)))
                        }
                    })
                    .into_any_element()
            }
            RecordControl::Starting => status(IconName::Mic, m.starting_mic.into()).id("rec-starting").into_any_element(),
            RecordControl::Stopping { .. } => {
                let text = if snap.unsent_seconds > 0. { (m.saving_left)(&span_text(es_core::recording::timeline::span(snap.unsent_seconds))) } else { m.saving.into() };
                status(IconName::Save, text).id("rec-stopping").tooltip(ui::tip(m.saving_title)).into_any_element()
            }
            RecordControl::Running { paused, other_doc, trouble } => {
                let other_title = other_doc.as_deref().map(|d| self.doc_title(d).unwrap_or_default());
                let main_title = match &other_title {
                    Some(t) => (m.other_doc_title)(t),
                    None => (m.this_doc_title)(&snap.title),
                };
                let main = h_flex()
                    .id("rec-main")
                    .min_w_0()
                    .h_full()
                    .gap(px(6.))
                    .pl(px(6.))
                    .pr(px(4.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text)
                    .cursor(CursorStyle::PointingHand)
                    .child(div().flex_none().size(px(10.)).rounded_full().bg(if paused { t.warn } else { extra.rec }))
                    .child(div().min_w(px(42.)).child(format_clock(snap.seconds)))
                    .when(paused, |b| b.child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.warn).child(m.paused)))
                    .when_some(other_title.clone(), |b, title| {
                        b.child(div().max_w(px(180.)).truncate().font_weight(FontWeight::MEDIUM).text_color(t.text_2).child(format!("· {title}")))
                    })
                    .tooltip(ui::tip(main_title))
                    .on_click(cx.listener(move |this, _, window, cx| match &other_doc {
                        Some(doc) => this.open_lecture(doc, window, cx),
                        None => this.show_recordings(cx),
                    }));
                // `.rec-meter`: green, then amber and red at the top of the range.
                let fill = level.clamp(0., 1.) as f32;
                let meter_color = if fill > 0.85 { extra.rec } else if fill > 0.65 { t.warn } else { t.ok };
                let meter = div().flex_none().w(px(44.)).h(px(6.)).rounded(px(3.)).bg(t.surface_3).overflow_hidden().child(div().h_full().w(relative(fill)).bg(meter_color));
                let trouble = trouble.map(|trouble| {
                    let text = match trouble {
                        BarTrouble::LoginToContinue => m.login_to_continue.to_string(),
                        BarTrouble::Offline(span) => (m.offline)(&span_text(span)),
                    };
                    let detail = snap.upload_error.as_ref().map(upload_error_text).unwrap_or_else(|| text.clone());
                    h_flex()
                        .id("rec-trouble")
                        .max_w(px(260.))
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(t.warn)
                        .child(Icon::new(IconName::TriangleAlert).size(px(13.)).flex_none())
                        .child(div().min_w_0().truncate().child(text))
                        .tooltip(ui::tip(detail))
                });
                // `.icon-btn.small` on the surface color.
                let icon_button = |id: &'static str, icon: IconName, color: Hsla| {
                    let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
                    h_flex()
                        .id(id)
                        .flex_none()
                        .size(px(24.))
                        .justify_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface)
                        .text_color(color)
                        .child(Icon::new(icon).size(px(13.)))
                        .map(|b| if busy { b.opacity(0.5) } else { b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(hover_border)) })
                };
                let toggle = if paused {
                    icon_button("rec-resume", IconName::Play, t.text)
                        .tooltip(ui::tip(m.resume))
                        .when(!busy, |b| b.on_click(cx.listener(|this, _, window, cx| this.resume_recording(window, cx))))
                } else {
                    icon_button("rec-pause", IconName::Pause, t.text).tooltip(ui::tip(m.pause_title)).when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.pause_recording(cx))))
                };
                h_flex()
                    .id("rec-bar")
                    .flex_none()
                    .min_w_0()
                    .h(px(30.))
                    .gap(px(6.))
                    .pl(px(2.))
                    .pr(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .map(|b| if paused { b.border_color(t.warn).bg(t.warn_soft) } else { b.border_color(extra.rec).bg(extra.rec_soft) })
                    .text_size(px(13.))
                    .child(main)
                    .when(!paused, |b| b.child(meter))
                    .children(trouble)
                    .child(toggle)
                    .child(
                        icon_button("rec-stop", IconName::Square, extra.rec)
                            .tooltip(ui::tip(m.stop_title))
                            .when(!busy, |b| b.on_click(cx.listener(|this, _, window, cx| this.stop_recording(window, cx)))),
                    )
                    .into_any_element()
            }
        };
        Some(element)
    }

    // ---- the strip --------------------------------------------------------------------------------------------

    /// Under the top bar (`.rec-strip`): the live transcript, an interrupted recording to continue, recording problems.
    pub(crate) fn render_recording_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &es_i18n::msg().recording.strip;
        let t = tokens(cx);
        let recorder = self.recorder.read(cx);
        let snap = &recorder.snapshot;
        let feed = self.strip_feed.as_ref().and_then(|(d, r)| self.feeds.read(cx).snapshot(d, r));
        let segments = feed.map_or(&[][..], |f| f.segments.as_slice());
        let transcribed = feed.and_then(|f| f.info.as_ref()).map_or(0., |i| i.transcribed_sec);
        let collapsed = self.ui.layout().live_strip_collapsed;
        let view = strip_view(snap, segments, transcribed, collapsed, false)?;
        let busy = self.rec_busy;
        let border = t.border;
        let row = move || h_flex().w_full().flex_wrap().gap_x(px(10.)).gap_y(px(6.)).px(px(14.)).py(px(6.)).border_b_1().border_color(border);
        let mut strip = v_flex().flex_none().w_full().border_b_1().border_color(t.border).bg(t.surface).text_size(px(13.)).text_color(t.text);

        for (i, r) in view.interrupted.iter().enumerate() {
            let rec = r.recording;
            let (before, after) = match r.unsent {
                Some(unsent) => (m.interrupted_sending)(&format_clock(rec.seconds), &span_text(unsent)),
                None => (m.interrupted)(&format_clock(rec.seconds)),
            };
            let (id, id2) = (rec.id.clone(), rec.id.clone());
            strip = strip.child(
                row()
                    .bg(t.warn_soft)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .child(Icon::new(IconName::Mic).size(px(15.)).mr(px(4.)))
                            .child(before)
                            .child(div().font_weight(FontWeight::BOLD).child(format!("‘{}’", rec.title)))
                            .child(after),
                    )
                    .child(
                        ui::small_button(("rec-continue", i), Some(IconName::Mic), Some(m.continue_.into()), ui::Tone::Accent, !busy, &t)
                            .when(!busy, |b| b.on_click(cx.listener(move |this, _, window, cx| this.continue_interrupted(id.clone(), window, cx)))),
                    )
                    .child(
                        ui::small_button(("rec-finish", i), None, Some(m.finish_here.into()), ui::Tone::Plain, !busy, &t)
                            .tooltip(ui::tip(m.finish_here_title))
                            .when(!busy, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.recorder.update(cx, |r, cx| r.finish_interrupted(&id2, cx)).detach();
                                }))
                            }),
                    ),
            );
        }
        if let Some(problem) = view.mic_problem {
            strip = strip.child(
                row()
                    .bg(t.warn_soft)
                    .text_color(t.warn)
                    .child(h_flex().gap(px(4.)).child(Icon::new(IconName::TriangleAlert).size(px(15.))).child(mic_problem_text(problem))),
            );
        }
        if let Some(live) = &view.live {
            let line = match live.line {
                LiveLine::WaitingFirst => m.waiting_first.to_string(),
                LiveLine::Behind(span) => (m.behind)(&span_text(span)),
                LiveLine::NearlyLive => m.nearly_live.to_string(),
                LiveLine::AfterStop => m.after_stop.to_string(),
            };
            let recorded_here = self.open_doc_id(cx).is_some() && self.open_doc_id(cx) == snap.doc_id;
            let head = h_flex()
                .min_h(px(24.))
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.text_2)
                        .child(Icon::new(IconName::NotebookPen).size(px(14.)))
                        .child(m.live_title),
                )
                .child(div().text_size(px(12.)).text_color(t.muted).child(line))
                .child(div().flex_1())
                .when(recorded_here, |h| h.child(ui::tiny_button("rec-strip-tab", None, m.recording_tab, &t).on_click(cx.listener(|this, _, _, cx| this.show_recordings(cx)))))
                .when(live.can_collapse, |h| {
                    h.child(
                        ui::tiny_button("rec-strip-toggle", None, if collapsed { m.expand } else { m.collapse }, &t)
                            .child(Icon::new(if collapsed { IconName::ChevronDown } else { IconName::ChevronUp }).size(px(12.5)))
                            .tooltip(ui::tip(if collapsed { m.expand_title } else { m.collapse_title }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let layout = this.ui.layout_mut();
                                layout.live_strip_collapsed = !layout.live_strip_collapsed;
                                this.ui.save();
                                cx.notify();
                            })),
                    )
                });
            let lines = (!live.lines.is_empty()).then(|| {
                v_flex().mt(px(2.)).children(live.lines.iter().map(|s| {
                    h_flex()
                        .items_baseline()
                        .gap(px(4.))
                        .line_height(px(20.))
                        .child(div().flex_none().text_size(px(11.)).text_color(t.muted).child(format_clock(s.start)))
                        .child(div().flex_1().min_w_0().when(collapsed, |d| d.truncate()).child(s.text.clone()))
                }))
            });
            strip = strip.child(v_flex().px(px(14.)).pt(px(5.)).pb(px(7.)).child(head).children(lines));
        }
        Some(strip.id("rec-strip").into_any_element())
    }
}
