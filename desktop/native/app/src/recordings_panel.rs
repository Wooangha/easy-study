//! The 녹음 tab (web/src/components/recording/RecordingsPanel.tsx and Transcript.tsx; DESIGN §22): record, the
//! recordings of the open lecture (status, progress), and for the selected one its transcript (the focused slide or
//! all of it under slide headers; a click plays from there), "여기부터 p.N" markers, "AI 정밀 정렬", rename and delete.
//! The decisions are es_core::recording::panel's; the live views of the recordings are feeds.rs's.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use es_api::{Client, DocMeta};
use es_core::recording::labels::{
    AlignModel, LanguageLabel, StatusIcon, StatusText, StatusTitle, Tone, ai_align_model_label, alignment_label, duration_line, is_live,
    recording_language_label, recording_status, transcript_fraction,
};
use es_core::recording::markers::{MarkerAction, MarkerLabel, marker_label};
use es_core::recording::panel::{
    AlignButton, DetailMenuItem, LineMenuItem, MarkerEditor, MarkersPut, POLL_MS, RecorderHere, RecordingList, SlideFollower, TranscriptMode,
    TranscriptView, active_segment_id, ai_align_provider, align_button, can_mark, detail_menu, line_marks, line_menu, marked_toast, pick_for, player_preparing, recorder_here,
    rename_title, selected_recording, transcript_view,
};
use es_core::recording::settings::StoredRecordingSettings;
use es_core::recording::timeline::format_clock;
use es_core::types::{AlignmentKind, AlignmentMarker, ProviderInfo, RecordingInfo, RecordingSource, TranscriptSegment, TranscriptStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::asr_settings::{AsrPanel, AsrPanelEvent};
use crate::audio_player::{AudioPlayer, AudioPlayerEvent};
use crate::feeds::{FeedsChanged, RecordingFeeds};
use crate::recording_uploads::RecordingUploads;
use crate::recorder::Recorder;

/// What the tab asks of the workspace.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordingsPanelEvent {
    /// Show this slide.
    GoTo(u32),
    /// The record button (the workspace asks about recording rules once, then starts).
    Start,
    /// "녹음 끝내기" of a live recording another device was making (the workspace's dialog).
    FinishElsewhere(Box<RecordingInfo>),
    /// "현재 슬라이드" / "전체", kept on this device.
    Mode(TranscriptMode),
    /// The speech-recognition settings changed (kept on this device).
    Settings(StoredRecordingSettings),
    /// "녹음 파일 올리기": the workspace asks for the files.
    Upload,
    /// The player's speed, "슬라이드 따라가기" and "그때 필기 재생" changed (kept on this device).
    Player(PlayerPrefs),
    /// The selected recording's playhead (its id and seconds; None without a player), and whether 그때 필기 재생 is on.
    Playhead { head: Option<(String, f64)>, replay: bool },
}

/// The player's settings, kept on this device, and where it keeps the audio it downloads.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerPrefs {
    pub cache_dir: PathBuf,
    pub rate: f64,
    pub follow: bool,
    pub replay: bool,
}

pub struct RecordingsPanel {
    client: Arc<Client>,
    pub doc: DocMeta,
    /// The slide the viewer shows.
    pub focused: u32,
    recorder: Entity<Recorder>,
    feeds: Entity<RecordingFeeds>,
    uploads: Entity<RecordingUploads>,
    providers: Vec<ProviderInfo>,
    /// The provider chosen for new sessions: the default of "AI 정밀 정렬".
    choice: Option<String>,
    pub list: RecordingList,
    /// The recording picked (the one recorded here is picked when it starts).
    picked: Option<String>,
    /// The recording whose feed this tab watches (the selected one).
    watched: Option<String>,
    markers: MarkerEditor,
    markers_of: Option<String>,
    mode: TranscriptMode,
    /// The tab is shown: the list polls while something is in progress.
    shown: bool,
    polling: Option<Task<()>>,
    renaming: Option<Entity<InputState>>,
    ai_open: bool,
    ai_provider: Option<String>,
    ai_busy: bool,
    /// The speech-recognition settings (shown while 설정 is open) and their notice.
    asr: Entity<AsrPanel>,
    settings_open: bool,
    /// The selected recording's player, and what it follows.
    player: Option<(Entity<AudioPlayer>, Subscription)>,
    prefs: PlayerPrefs,
    follower: SlideFollower,
    /// The line playing, and where it was drawn (kept in view while playing).
    active: Option<u64>,
    active_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    reveal_active: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RecordingsPanelEvent> for RecordingsPanel {}

impl RecordingsPanel {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Arc<Client>,
        doc: DocMeta,
        focused: u32,
        recorder: Entity<Recorder>,
        feeds: Entity<RecordingFeeds>,
        uploads: Entity<RecordingUploads>,
        providers: Vec<ProviderInfo>,
        choice: Option<String>,
        mode: TranscriptMode,
        stored: StoredRecordingSettings,
        prefs: PlayerPrefs,
        cx: &mut Context<Self>,
    ) -> Self {
        let asr = cx.new(|cx| AsrPanel::new(client.clone(), stored, cx));
        let subscriptions = vec![
            cx.observe(&asr, |_, _, cx| cx.notify()),
            cx.observe(&uploads, |_, _, cx| cx.notify()),
            cx.subscribe(&asr, |_, _, AsrPanelEvent::Changed(settings), cx| cx.emit(RecordingsPanelEvent::Settings(settings.clone()))),
            cx.observe(&recorder, |this, recorder, cx| {
                // The recording started here is the one shown.
                if let Some(rid) = pick_for(&recorder.read(cx).snapshot, &this.doc.id, None)
                    && this.picked.as_deref() != Some(rid.as_str())
                {
                    this.picked = Some(rid);
                    this.sync_selection(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&feeds, |this, _, FeedsChanged(doc, rid), cx| {
                if *doc == this.doc.id && this.watched.as_deref() == Some(rid.as_str()) {
                    this.sync_markers(cx);
                    cx.notify();
                }
            }),
        ];
        let mut list = RecordingList::default();
        list.set_doc(Some(&doc.id));
        let mut this = RecordingsPanel {
            client,
            doc,
            focused,
            recorder,
            feeds,
            uploads,
            providers,
            choice,
            list,
            picked: None,
            watched: None,
            markers: MarkerEditor::default(),
            markers_of: None,
            mode,
            shown: false,
            polling: None,
            renaming: None,
            ai_open: false,
            ai_provider: None,
            ai_busy: false,
            asr,
            settings_open: false,
            player: None,
            prefs,
            follower: SlideFollower::default(),
            active: None,
            active_bounds: Rc::new(Cell::new(None)),
            reveal_active: false,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    /// The lecture is left: its recording is no longer watched (the feed lingers a moment, then goes).
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.polling = None;
        self.drop_player(cx);
        if let Some(rid) = self.watched.take() {
            let doc = self.doc.id.clone();
            self.feeds.update(cx, |f, cx| f.unwatch(&doc, &rid, cx));
        }
    }

    pub fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        if self.focused != slide {
            self.focused = slide;
            cx.notify();
        }
    }

    /// The tab is shown (or not): the list is read again, and polled while something is in progress.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.refresh(cx);
            self.asr.update(cx, |a, cx| a.refresh(cx));
        }
    }

    /// A recording changed somewhere: the list is read again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let seq = self.list.begin_refresh();
        let (client, doc) = (self.client.clone(), self.doc.id.clone());
        cx.spawn(async move |this, cx| {
            let d = doc.clone();
            let result = cx.background_executor().spawn(async move { client.recordings(&d) }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(list) => {
                        if this.list.refreshed(&doc, seq, list.clone()) {
                            this.feeds.update(cx, |f, cx| {
                                for info in &list {
                                    f.update_info(info, cx);
                                }
                            });
                        }
                    }
                    Err(e) => this.list.failed(&doc, e.to_string()),
                }
                this.sync_selection(cx);
                this.poll(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The server's word on a recording of this lecture (the recorder, a rename).
    pub fn patch(&mut self, info: &RecordingInfo, cx: &mut Context<Self>) {
        self.list.patch(info);
        self.sync_player(cx);
        cx.notify();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        if !self.list.should_poll(self.shown) {
            self.polling = None;
            return;
        }
        if self.polling.is_some() {
            return;
        }
        self.polling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(POLL_MS)).await;
            let _ = this.update(cx, |this, cx| {
                this.polling = None;
                if this.list.should_poll(this.shown) {
                    this.refresh(cx);
                }
            });
        }));
    }

    /// The selected recording (with the freshest info: its feed's).
    pub fn selected(&self, cx: &App) -> Option<RecordingInfo> {
        let list = self.list.list()?;
        let info = selected_recording(list, self.picked.as_deref())?;
        let feed = self.feeds.read(cx).snapshot(&self.doc.id, &info.id).and_then(|f| f.info.clone());
        Some(feed.unwrap_or_else(|| info.clone()))
    }

    /// The selected recording's feed is the one watched; its markers are the ones edited.
    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.list.list().and_then(|l| selected_recording(l, self.picked.as_deref())).cloned();
        let rid = selected.as_ref().map(|i| i.id.clone());
        if rid == self.watched {
            self.sync_player(cx);
            return;
        }
        let doc = self.doc.id.clone();
        let old = std::mem::replace(&mut self.watched, rid);
        self.feeds.update(cx, |f, cx| {
            if let Some(old) = old {
                f.unwatch(&doc, &old, cx);
            }
            if let Some(info) = &selected {
                f.watch(&doc, &info.id, Some(info), cx);
            }
        });
        self.renaming = None;
        self.ai_open = false;
        self.markers_of = None;
        self.sync_markers(cx);
        self.sync_player(cx);
    }

    // ---- the player ---------------------------------------------------------------------------------------------

    /// The selected recording has its player (a new one when another is selected); it learns the server's word.
    fn sync_player(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.selected(cx) else {
            self.drop_player(cx);
            return;
        };
        if let Some((player, _)) = &self.player
            && player.read(cx).recording_id() == info.id
        {
            player.update(cx, |p, cx| p.set_info(&info, cx));
            return;
        }
        self.drop_player(cx);
        let (client, dir, rate) = (self.client.clone(), self.prefs.cache_dir.clone(), self.prefs.rate);
        let player = cx.new(|cx| AudioPlayer::new(client, dir, &info, rate, cx));
        let subscription = cx.subscribe(&player, |this, _, event: &AudioPlayerEvent, cx| this.on_player(event, cx));
        self.player = Some((player, subscription));
        self.follower = SlideFollower::default();
        self.active = None;
        self.emit_playhead(cx);
    }

    fn drop_player(&mut self, cx: &mut Context<Self>) {
        if self.player.take().is_some() {
            self.active = None;
            cx.emit(RecordingsPanelEvent::Playhead { head: None, replay: self.prefs.replay });
        }
    }

    fn on_player(&mut self, event: &AudioPlayerEvent, cx: &mut Context<Self>) {
        match event {
            AudioPlayerEvent::Time(_) | AudioPlayerEvent::Playing(_) => {
                self.follow(cx);
                self.emit_playhead(cx);
            }
            AudioPlayerEvent::RateChanged(rate) => {
                self.prefs.rate = *rate;
                cx.emit(RecordingsPanelEvent::Player(self.prefs.clone()));
            }
            AudioPlayerEvent::NoPlayableFile => {}
        }
        cx.notify();
    }

    /// 슬라이드 따라가기 (the slide being discussed), and the line playing kept in view.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some((player, _)) = &self.player else { return };
        let (t, playing) = {
            let p = player.read(cx);
            (p.time(), p.playing())
        };
        let segments = self.watched.as_ref().and_then(|rid| self.feeds.read(cx).snapshot(&self.doc.id, rid)).map(|f| f.segments.clone()).unwrap_or_default();
        if let Some(slide) = self.follower.update(self.prefs.follow, playing, &segments, t, self.focused) {
            cx.emit(RecordingsPanelEvent::GoTo(slide));
        }
        let active = active_segment_id(&segments, t);
        if active != self.active {
            self.active = active;
            self.reveal_active = playing && active.is_some();
        }
    }

    fn emit_playhead(&mut self, cx: &mut Context<Self>) {
        let head = self.player.as_ref().map(|(p, _)| {
            let p = p.read(cx);
            (p.recording_id().to_string(), p.time())
        });
        cx.emit(RecordingsPanelEvent::Playhead { head, replay: self.prefs.replay });
    }

    /// The speech-recognition settings changed in 설정.
    pub fn set_asr_stored(&mut self, stored: StoredRecordingSettings, cx: &mut Context<Self>) {
        self.asr.update(cx, |a, cx| a.set_stored(stored, cx));
    }

    /// The selected recording's player.
    pub fn player(&self) -> Option<&Entity<AudioPlayer>> {
        self.player.as_ref().map(|(p, _)| p)
    }

    pub fn set_follow(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.follow = on;
        self.follower = SlideFollower::default();
        cx.emit(RecordingsPanelEvent::Player(self.prefs.clone()));
        self.follow(cx);
        cx.notify();
    }

    pub fn set_replay(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.replay = on;
        cx.emit(RecordingsPanelEvent::Player(self.prefs.clone()));
        self.emit_playhead(cx);
        cx.notify();
    }

    /// The markers the server holds for the selected recording (unless an edit is on its way).
    fn sync_markers(&mut self, cx: &mut Context<Self>) {
        let Some(rid) = self.watched.clone() else { return };
        let server = self.feeds.read(cx).snapshot(&self.doc.id, &rid).and_then(|f| f.markers.clone());
        if self.markers_of.as_deref() != Some(rid.as_str()) {
            self.markers = MarkerEditor::new(server.as_deref(), &serde_json::Value::Null);
            self.markers_of = Some(rid);
        } else if let Some(server) = server
            && !self.markers.pending()
        {
            self.markers.server_markers(&server);
        }
    }

    pub fn pick(&mut self, rid: String, cx: &mut Context<Self>) {
        self.picked = Some(rid);
        self.sync_selection(cx);
        cx.notify();
    }

    // ---- actions ------------------------------------------------------------------------------------------------

    /// "여기부터 p.N", "여기부터 슬라이드 밖", a marker removed or all cleared: the whole list goes to the server, which
    /// re-aligns the transcript.
    pub fn mark(&mut self, action: MarkerAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rid) = self.watched.clone() else { return };
        let Some(put) = self.markers.apply(&action, self.doc.page_count) else { return };
        cx.notify();
        let (client, doc) = (self.client.clone(), self.doc.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let (d, r, markers) = (doc.clone(), rid.clone(), put.markers.clone());
            let result = cx.background_executor().spawn(async move { client.put_markers(&d, &r, &markers) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.marked(&rid, put, &action, result, window, cx);
            });
        })
        .detach();
    }

    fn marked(
        &mut self,
        rid: &str,
        put: MarkersPut,
        action: &MarkerAction,
        result: es_api::Result<es_core::types::RecordingTranscript>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = &es_i18n::msg().recording;
        let current = self.markers_of.as_deref() == Some(rid);
        match result {
            Ok(transcript) => {
                if current {
                    self.markers.saved(&put);
                }
                let doc = self.doc.id.clone();
                self.feeds.update(cx, |f, cx| f.set_transcript(&doc, rid, &transcript, cx));
                if let Some(label) = marked_toast(action) {
                    let text = match label {
                        MarkerLabel::Slide(n) => (m.detail.marked_slide)(n),
                        MarkerLabel::OffSlide => m.detail.marked_off.to_string(),
                    };
                    window.push_notification(Notification::success(text), cx);
                }
                // The list shows "수동 마커" and the alignment.
                self.refresh(cx);
            }
            Err(e) => {
                if current {
                    self.markers.failed(put);
                }
                window.push_notification(Notification::error((m.markers.save_failed)(&e.to_string())), cx);
            }
        }
        cx.notify();
    }

    /// The title being typed (이름 바꾸기), if any.
    pub fn rename_input(&self) -> Option<&Entity<InputState>> {
        self.renaming.as_ref()
    }

    pub fn start_rename(&mut self, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title.to_string()));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let typed = input.read(cx).value().to_string();
                this.finish_rename(typed, window, cx);
            }
            _ => {}
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.renaming = Some(input);
        cx.notify();
    }

    fn finish_rename(&mut self, typed: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_none() {
            return;
        }
        cx.notify();
        let Some(info) = self.selected(cx) else { return };
        let Some(title) = rename_title(&typed, &info.title) else { return };
        let (client, doc, rid) = (self.client.clone(), self.doc.id.clone(), info.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.rename_recording(&doc, &rid, &title) }).await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(next) => {
                    this.list.patch(&next);
                    this.feeds.update(cx, |f, cx| f.update_info(&next, cx));
                    cx.notify();
                }
                Err(e) => {
                    let text = (es_i18n::msg().recording.detail.rename_failed)(&e.to_string());
                    window.push_notification(Notification::error(text), cx);
                }
            });
        })
        .detach();
    }

    pub fn delete(&mut self, info: RecordingInfo, window: &mut Window, cx: &mut Context<Self>) {
        let d = &es_i18n::msg().recording.detail.delete_confirm;
        let message = if is_live(info.status) { d.message_live } else { d.message };
        let panel = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (panel, info) = (panel.clone(), info.clone());
            alert
                .title((d.title)(&info.title))
                .description(message)
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(d.confirm_label)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let info = info.clone();
                    let _ = panel.update(cx, |this, cx| this.really_delete(info, window, cx));
                    true
                })
        });
    }

    fn really_delete(&mut self, info: RecordingInfo, window: &mut Window, cx: &mut Context<Self>) {
        // The recording made here stops first, and its local audio goes.
        self.recorder.update(cx, |r, cx| r.discard(&info.id, cx));
        let (client, doc, rid) = (self.client.clone(), self.doc.id.clone(), info.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = rid.clone();
            let result = cx.background_executor().spawn(async move { client.delete_recording(&doc, &r) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let d = &es_i18n::msg().recording.detail;
                match result {
                    Ok(()) => {
                        this.list.remove_locally(&rid);
                        window.push_notification(Notification::success((d.deleted)(&info.title)), cx);
                    }
                    Err(e) => window.push_notification(Notification::error((d.delete_failed)(&e.to_string())), cx),
                }
                this.sync_selection(cx);
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn start_ai_align(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.selected(cx) else { return };
        let Some(provider) = self.ai_provider.clone().or_else(|| ai_align_provider(&self.providers, self.choice.as_deref()).map(|p| p.id.clone()))
        else {
            return;
        };
        self.ai_busy = true;
        cx.notify();
        let (client, doc, rid) = (self.client.clone(), self.doc.id.clone(), info.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let (d, r) = (doc.clone(), rid.clone());
            // No model: the server aligns with a small, fast one (not the chat's).
            let result = cx.background_executor().spawn(async move { client.align_with_ai(&d, &r, &provider, None) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ai_busy = false;
                let m = &es_i18n::msg().recording.ai_align;
                match result {
                    Ok(()) => {
                        this.ai_open = false;
                        this.feeds.update(cx, |f, cx| f.start_aligning(&doc, &rid, cx));
                        window.push_notification(Notification::success(m.started), cx);
                    }
                    Err(e) => window.push_notification(Notification::error((m.failed)(&e.to_string())), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: TranscriptMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.emit(RecordingsPanelEvent::Mode(mode));
            cx.notify();
        }
    }

    /// A memo's link to a moment of recording `rid`: that recording, played from `t` (once the list knows it).
    pub fn play_request(&mut self, rid: &str, t: f64, window: &mut Window, cx: &mut Context<Self>) {
        match self.list.list() {
            Some(list) if !list.iter().any(|r| r.id == rid) => {
                window.push_notification(Notification::info(es_i18n::msg().annot.recording_missing), cx);
            }
            _ => {
                self.pick(rid.to_string(), cx);
                self.play_from(t, window, cx);
            }
        }
    }

    /// Play from `t` (a recording without audio says so).
    fn play_from(&mut self, t: f64, window: &mut Window, cx: &mut Context<Self>) {
        let playable = self.selected(cx).is_some_and(|i| i.playback.is_some());
        match self.player.as_ref().map(|(p, _)| p.clone()) {
            Some(player) if playable => player.update(cx, |p, cx| p.play_from(t, cx)),
            _ => window.push_notification(Notification::info(es_i18n::msg().recording.detail.no_playable_file), cx),
        }
    }

    // ---- rendering ----------------------------------------------------------------------------------------------

    /// The files of this lecture being uploaded: name, percent, cancel, progress.
    fn render_uploads(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let rows: Vec<(u64, String, f64)> = self.uploads.read(cx).list.of_doc(&self.doc.id).map(|u| (u.id, u.name.clone(), u.fraction)).collect();
        if rows.is_empty() {
            return None;
        }
        let uploads = self.uploads.downgrade();
        Some(
            v_flex()
                .flex_none()
                .px_3()
                .pb_2()
                .gap_1p5()
                .children(rows.into_iter().map(|(id, name, fraction)| {
                    let uploads = uploads.clone();
                    v_flex()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(Icon::new(IconName::Upload).small())
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{}%", (fraction * 100.).round())))
                                .child(Button::new(("rec-upload-cancel", id as usize)).xsmall().ghost().label(es_i18n::msg().common.cancel).on_click(move |_, _, cx| {
                                    let _ = uploads.update(cx, |u, _| u.cancel(id));
                                })),
                        )
                        .child(progress_bar(fraction, cx))
                }))
                .into_any_element(),
        )
    }

    /// The markers of the selected recording, and whether an edit is on its way to the server.
    pub fn markers(&self) -> (&[AlignmentMarker], bool) {
        (self.markers.markers(), self.markers.pending())
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording;
        let theme = cx.theme().clone();
        let snap = &self.recorder.read(cx).snapshot;
        let here = recorder_here(snap, &self.doc.id);
        let record: AnyElement = match here {
            RecorderHere::Here => {
                let paused = snap.phase == es_core::recording::recorder::RecorderPhase::Paused;
                let state = match snap.phase {
                    es_core::recording::recorder::RecorderPhase::Stopping => m.panel.saving,
                    _ if paused => m.status.paused,
                    _ => m.status.recording,
                };
                let rid = snap.recording_id.clone();
                h_flex()
                    .id("rec-live-chip")
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_sm()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(theme.accent))
                    .child(div().size(px(8.)).rounded_full().bg(if paused { theme.muted_foreground } else { theme.danger }))
                    .child(format!("{state} {}", format_clock(snap.seconds)))
                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.panel.live_chip_title).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(rid) = rid.clone() {
                            this.pick(rid, cx);
                        }
                    }))
                    .into_any_element()
            }
            _ => {
                let elsewhere = here == RecorderHere::Elsewhere;
                Button::new("rec-panel-start")
                    .xsmall()
                    .outline()
                    .icon(IconName::Mic)
                    .label(m.panel.start)
                    .disabled(elsewhere || snap.phase == es_core::recording::recorder::RecorderPhase::Starting)
                    .tooltip(if elsewhere { m.panel.recording_elsewhere } else { m.panel.start_title })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingsPanelEvent::Start)))
                    .into_any_element()
            }
        };
        h_flex()
            .flex_none()
            .w_full()
            .gap_1()
            .px_2()
            .py_1p5()
            .child(record)
            .child({
                let no_ffmpeg = es_core::recording::panel::upload_disabled(self.asr.read(cx).status().map(|s| s.ffmpeg_available));
                Button::new("rec-upload")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Upload)
                    .label(m.panel.upload)
                    .disabled(no_ffmpeg)
                    .tooltip(if no_ffmpeg { m.panel.upload_no_ffmpeg } else { m.panel.upload_title })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingsPanelEvent::Upload)))
            })
            .child(div().flex_1())
            .child(
                Button::new("rec-settings")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Settings)
                    .label(es_i18n::msg().settings.title)
                    .selected(self.settings_open)
                    .tooltip(m.panel.settings_title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("rec-refresh")
                    .xsmall()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip(m.panel.refresh)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn render_list(&self, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg();
        let theme = cx.theme().clone();
        if let Some(error) = self.list.error() {
            return h_flex()
                .px_3()
                .gap_2()
                .text_sm()
                .text_color(theme.danger)
                .child(Icon::new(IconName::TriangleAlert).small())
                .child((m.recording.panel.list_failed)(error))
                .child(Button::new("rec-list-retry").xsmall().ghost().label(m.common.retry).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                .into_any_element();
        }
        let Some(list) = self.list.list() else {
            return div().px_3().text_sm().text_color(theme.muted_foreground).child(m.main.loading).into_any_element();
        };
        if list.is_empty() {
            if self.uploads.read(cx).list.of_doc(&self.doc.id).next().is_some() {
                return div().into_any_element();
            }
            return self.render_empty(cx).into_any_element();
        }
        let feeds = self.feeds.read(cx);
        v_flex()
            .px_2()
            .gap_0p5()
            .children(list.iter().enumerate().map(|(i, listed)| {
                let on = selected == Some(listed.id.as_str());
                let fresh = if on { feeds.snapshot(&self.doc.id, &listed.id).and_then(|f| f.info.clone()) } else { None };
                let r = fresh.unwrap_or_else(|| listed.clone());
                let rid = r.id.clone();
                let duration = duration_line(&r);
                let mut sub = format!("{} {} · {}", es_i18n::format_date(&r.created_at), es_i18n::format_time(&r.created_at), duration.total);
                if let Some(t) = &duration.transcribed {
                    sub = format!("{} {} · {}", es_i18n::format_date(&r.created_at), es_i18n::format_time(&r.created_at), (m.recording.duration_live)(&duration.total, t));
                }
                if r.language == es_core::types::RecordingLanguage::Auto && r.detected_language.is_some() {
                    sub.push_str(&format!(" · {}", language_text(&r)));
                }
                let fraction = (r.status == es_core::types::RecordingStatus::Ready && r.transcript_status == TranscriptStatus::Running)
                    .then(|| transcript_fraction(&r))
                    .flatten();
                v_flex()
                    .id(("rec-row", i))
                    .w_full()
                    .gap_0p5()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .cursor(CursorStyle::PointingHand)
                    .when(on, |row| row.bg(theme.accent))
                    .when(!on, |row| row.hover(|s| s.bg(theme.accent.opacity(0.5))))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(Icon::new(if r.source == RecordingSource::Live { IconName::Mic } else { IconName::Upload }).small())
                            .child(div().min_w_0().truncate().child(r.title.clone())),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(status_badge(&r, cx))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(sub)),
                    )
                    .when_some(fraction, |row, f| row.child(progress_bar(f, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(rid.clone(), cx)))
            }))
            .into_any_element()
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording.panel;
        let theme = cx.theme().clone();
        let (before, between, _after) = m.empty_body;
        let tip = |icon: IconName, text: &'static str| {
            h_flex().gap_2().items_start().text_sm().child(Icon::new(icon).small().text_color(theme.muted_foreground)).child(div().flex_1().child(text))
        };
        v_flex()
            .px_4()
            .py_6()
            .gap_3()
            .items_center()
            .child(Icon::new(IconName::Mic).large().text_color(theme.muted_foreground))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(m.empty_title))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(format!("{before}{}{between}", m.start).trim_end().to_string()),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(tip(IconName::MessageCircle, m.tip_ask))
                    .child(tip(IconName::GalleryVerticalEnd, m.tip_slides))
                    .child(tip(IconName::Play, m.tip_replay))
                    .child(tip(IconName::Lock, m.tip_local)),
            )
    }

    fn render_detail(&mut self, info: &RecordingInfo, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording;
        let theme = cx.theme().clone();
        let feed = self.feeds.read(cx).snapshot(&self.doc.id, &info.id).cloned();
        let segments: Vec<TranscriptSegment> = feed.as_ref().map(|f| f.segments.clone()).unwrap_or_default();
        let aligning = feed.as_ref().is_some_and(|f| f.aligning);
        let live = is_live(info.status);
        let markers: Vec<AlignmentMarker> = self.markers.markers().to_vec();

        // The head: the title (or its name field), "AI 정밀 정렬", the menu.
        let title: AnyElement = match &self.renaming {
            Some(input) => div().flex_1().child(Input::new(input).small()).into_any_element(),
            None => div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(info.title.clone()).into_any_element(),
        };
        let align = align_button(info, aligning);
        let align_btn = Button::new("rec-align")
            .xsmall()
            .ghost()
            .icon(if align == AlignButton::Aligning { IconName::Hourglass } else { IconName::Bot })
            .label(if align == AlignButton::Aligning { m.detail.aligning } else { m.detail.align })
            .selected(self.ai_open)
            .disabled(align != AlignButton::Ready)
            .tooltip(match align {
                AlignButton::Ready => m.detail.align_title,
                AlignButton::Aligning => m.detail.aligning_title,
                AlignButton::AfterTranscript => m.detail.align_after_transcript,
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai_open = !this.ai_open;
                cx.notify();
            }));
        let menu_items = detail_menu(info, &self.recorder.read(cx).snapshot, &markers);
        let panel = cx.entity().downgrade();
        let menu_info = info.clone();
        let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let mut menu = menu;
            let d = &es_i18n::msg().recording.detail;
            for item in &menu_items {
                let (panel, info) = (panel.clone(), menu_info.clone());
                menu = match item {
                    DetailMenuItem::Finish => menu.item(PopupMenuItem::new(d.finish).on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |_, cx| cx.emit(RecordingsPanelEvent::FinishElsewhere(Box::new(info.clone()))));
                    })),
                    DetailMenuItem::Rename => menu.item(PopupMenuItem::new(es_i18n::msg().common.rename).on_click(move |_, window, cx| {
                        let _ = panel.update(cx, |this, cx| this.start_rename(&info.title, window, cx));
                    })),
                    DetailMenuItem::ClearMarkers => menu.item(PopupMenuItem::new(d.clear_markers).on_click(move |_, window, cx| {
                        let _ = panel.update(cx, |this, cx| this.mark(MarkerAction::Clear, window, cx));
                    })),
                    DetailMenuItem::Delete => menu.separator().item(PopupMenuItem::new(d.delete).on_click(move |_, window, cx| {
                        let _ = panel.update(cx, |this, cx| this.delete(info.clone(), window, cx));
                    })),
                };
            }
            menu
        };
        let head = h_flex()
            .gap_1()
            .child(title)
            .child(align_btn)
            .child(Button::new("rec-menu").xsmall().ghost().icon(IconName::EllipsisVertical).tooltip((m.detail.menu)(&info.title)).dropdown_menu(menu));

        // Status, alignment, manual markers, language and model.
        let alignment = alignment_label(info.alignment).map(|kind| {
            let (text, title) = match kind {
                AlignmentKind::Timeline => (m.alignment.timeline, m.alignment.timeline_title),
                AlignmentKind::Lexical => (m.alignment.lexical, m.alignment.lexical_title),
                _ => (m.alignment.llm, m.alignment.llm_title),
            };
            badge(text.to_string(), Tone::Muted, None, Some(title.to_string()), "rec-align-badge", cx)
        });
        let meta = h_flex()
            .gap_2()
            .flex_wrap()
            .child(status_badge(info, cx))
            .children(alignment)
            .when(info.has_manual_markers, |row| row.child(badge(m.detail.manual_markers.into(), Tone::Muted, Some(IconName::MapPin), None, "rec-manual", cx)))
            .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{} · {}", language_text(info), info.model)));

        let mut detail = v_flex().w_full().gap_2().px_3().pt_2().border_t_1().border_color(theme.border).child(head).child(meta);
        if let Some(error) = &info.error {
            detail = detail.child(div().text_sm().text_color(theme.danger).child(error.clone()));
        }
        if self.ai_open && !aligning {
            detail = detail.child(self.render_ai_form(cx));
        }
        if info.has_manual_markers && markers.is_empty() {
            detail = detail.child(
                h_flex().gap_1().text_xs().text_color(theme.muted_foreground).child(Icon::new(IconName::MapPin).xsmall()).child(m.detail.markers_elsewhere),
            );
        }
        if !markers.is_empty() {
            detail = detail.child(self.render_marker_chips(&markers, window, cx));
        }

        // "현재 슬라이드 (p.N)" / "전체", and the number of sentences.
        let mode = self.mode;
        let mode_button = |id: &'static str, label: String, which: TranscriptMode| {
            Button::new(id).xsmall().ghost().label(label).selected(mode == which).on_click(cx.listener(move |this, _, _, cx| this.set_mode(which, cx)))
        };
        detail = detail.child(
            h_flex()
                .gap_1()
                .child(mode_button("rec-mode-current", (m.detail.current_slide)(self.focused), TranscriptMode::Current))
                .child(mode_button("rec-mode-all", m.detail.all.to_string(), TranscriptMode::All))
                .child(div().flex_1())
                .when(!segments.is_empty(), |row| row.child(div().text_xs().text_color(theme.muted_foreground).child((m.detail.sentences)(segments.len())))),
        );
        if let Some(error) = feed.as_ref().and_then(|f| f.error.clone()) {
            detail = detail.child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(Icon::new(IconName::TriangleAlert).small())
                    .child((m.detail.transcript_failed)(&error)),
            );
        }
        let loaded = feed.as_ref().is_none_or(|f| f.loaded);
        let transcript = if loaded {
            self.render_transcript(&segments, live, &markers, can_mark(&segments, aligning, info), cx)
        } else {
            div().text_sm().text_color(theme.muted_foreground).child(es_i18n::msg().main.loading).into_any_element()
        };
        let player_row = match self.player.as_ref().map(|(p, _)| p.clone()) {
            Some(player) => {
                let d = &m.detail;
                let toggles = vec![
                    Checkbox::new("rec-follow")
                        .small()
                        .label(d.follow)
                        .checked(self.prefs.follow)
                        .tooltip(d.follow_title)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.set_follow(*on, cx)))
                        .into_any_element(),
                    Checkbox::new("rec-replay")
                        .small()
                        .label(d.replay)
                        .checked(self.prefs.replay)
                        .tooltip(d.replay_title)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.set_replay(*on, cx)))
                        .into_any_element(),
                ];
                player.update(cx, |p, cx| p.render_controls(toggles, window, cx))
            }
            None => div().text_xs().text_color(theme.muted_foreground).child(if player_preparing(info) { m.detail.preparing } else { m.detail.no_playable_file }).into_any_element(),
        };
        self.keep_active_in_view();
        v_flex()
            .size_full()
            .child(detail)
            .child(div().id("rec-transcript").flex_1().min_h_0().px_3().py_2().overflow_y_scroll().track_scroll(&self.scroll).child(transcript))
            .child(div().flex_none().px_3().py_2().border_t_1().border_color(theme.border).child(player_row))
            .into_any_element()
    }

    /// The line playing came into view if it was out of it (by where it was drawn last).
    fn keep_active_in_view(&mut self) {
        if !self.reveal_active {
            return;
        }
        let Some(line) = self.active_bounds.get() else { return };
        self.reveal_active = false;
        let view = self.scroll.bounds();
        if line.top() >= view.top() && line.bottom() <= view.bottom() {
            return;
        }
        let offset = self.scroll.offset();
        let shift = line.top() - view.top() - view.size.height / 3.;
        self.scroll.set_offset(point(offset.x, (offset.y - shift).min(px(0.))));
    }

    fn render_marker_chips(&self, markers: &[AlignmentMarker], _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording;
        let theme = cx.theme().clone();
        h_flex()
            .gap_1()
            .flex_wrap()
            .child(div().text_xs().text_color(theme.muted_foreground).child(if self.markers.pending() { m.detail.markers_realigning } else { m.detail.markers }))
            .children(markers.iter().enumerate().map(|(i, mk)| {
                let label = match marker_label(mk) {
                    MarkerLabel::Slide(n) => (m.markers.to_slide)(n),
                    MarkerLabel::OffSlide => m.markers.to_off.to_string(),
                };
                let t = mk.t;
                h_flex()
                    .gap_0p5()
                    .pl_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(
                        div()
                            .id(("rec-marker", i))
                            .cursor(CursorStyle::PointingHand)
                            .child(format!("{} {label}", format_clock(t)))
                            .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.transcript.play_from_here).build(window, cx))
                            .on_click(cx.listener(move |this, _, window, cx| this.play_from(t, window, cx))),
                    )
                    .child(
                        Button::new(("rec-marker-x", i))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip(m.transcript.remove_marker)
                            .on_click(cx.listener(move |this, _, window, cx| this.mark(MarkerAction::Remove { t }, window, cx))),
                    )
            }))
    }

    fn render_ai_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording.ai_align;
        let theme = cx.theme().clone();
        let available: Vec<&ProviderInfo> = self.providers.iter().filter(|p| p.available).collect();
        let chosen = self
            .ai_provider
            .as_deref()
            .and_then(|id| available.iter().copied().find(|p| p.id == id))
            .or_else(|| ai_align_provider(&self.providers, self.choice.as_deref()));
        let (before, after) = m.intro;
        let mut form = v_flex()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_wrap()
                    .text_sm()
                    .child(before)
                    .child(Icon::new(IconName::MapPin).xsmall())
                    .child(after),
            );
        if available.is_empty() {
            return form
                .child(h_flex().gap_1().text_sm().text_color(theme.warning).child(Icon::new(IconName::TriangleAlert).small()).child(m.no_llm))
                .into_any_element();
        }
        let options: Vec<(String, String)> = available.iter().map(|p| (p.id.clone(), p.label.clone())).collect();
        let current = chosen.map(|p| p.id.clone());
        let panel = cx.entity().downgrade();
        let picker = Button::new("rec-ai-provider")
            .xsmall()
            .outline()
            .label(chosen.map(|p| p.label.clone()).unwrap_or_default())
            .dropdown_caret(true)
            .tooltip(m.llm_label)
            .dropdown_menu(move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                let mut menu = menu;
                for (id, label) in &options {
                    let (panel, id2) = (panel.clone(), id.clone());
                    menu = menu.item(PopupMenuItem::new(label.clone()).checked(current.as_deref() == Some(id.as_str())).on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |this, cx| {
                            this.ai_provider = Some(id2.clone());
                            cx.notify();
                        });
                    }));
                }
                menu
            });
        let model = chosen.map(|p| match ai_align_model_label(p) {
            AlignModel::Model(label) => (m.model)(&label),
            AlignModel::Default => (m.model)(es_i18n::msg().recording.default_model),
        });
        form = form.child(
            h_flex()
                .gap_2()
                .child(picker)
                .child(
                    Button::new("rec-ai-start")
                        .xsmall()
                        .primary()
                        .label(if self.ai_busy { m.starting } else { m.start })
                        .disabled(self.ai_busy || chosen.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.start_ai_align(window, cx))),
                )
                .children(model.map(|t| div().text_xs().text_color(theme.muted_foreground).child(t))),
        );
        form.into_any_element()
    }

    fn render_transcript(&self, segments: &[TranscriptSegment], live: bool, markers: &[AlignmentMarker], can_mark: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording.transcript;
        let theme = cx.theme().clone();
        let focused = self.focused;
        match transcript_view(segments, self.mode, focused, self.doc.page_count, live) {
            TranscriptView::Empty { live } => {
                div().text_sm().text_color(theme.muted_foreground).child(if live { m.empty_live } else { m.empty }).into_any_element()
            }
            TranscriptView::NoneOnSlide { prev, next, next_label } => v_flex()
                .gap_2()
                .text_sm()
                .child(
                    h_flex()
                        .gap_1()
                        .child(slide_chip(focused, cx))
                        .child(div().text_color(theme.muted_foreground).child(if live { m.nothing_on_slide_yet } else { m.nothing_on_slide })),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("rec-prev-slide")
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronLeft)
                                .label(format!("p.{}", focused.saturating_sub(1).max(1)))
                                .disabled(prev.is_none())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if let Some(p) = prev {
                                        cx.emit(RecordingsPanelEvent::GoTo(p));
                                    }
                                })),
                        )
                        .child(
                            Button::new("rec-next-slide")
                                .xsmall()
                                .ghost()
                                .label(format!("p.{next_label}"))
                                .icon(IconName::ChevronRight)
                                .disabled(next.is_none())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if let Some(n) = next {
                                        cx.emit(RecordingsPanelEvent::GoTo(n));
                                    }
                                })),
                        ),
                )
                .into_any_element(),
            TranscriptView::Groups(groups) => v_flex()
                .gap_3()
                .children(groups.into_iter().enumerate().map(|(gi, g)| {
                    let start = g.start;
                    let head = h_flex()
                        .gap_2()
                        .child(match g.slide {
                            Some(slide) => div()
                                .id(("rec-group-slide", gi))
                                .cursor(CursorStyle::PointingHand)
                                .child(slide_chip(slide, cx))
                                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.transcript.go_to_slide).build(window, cx))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(RecordingsPanelEvent::GoTo(slide))))
                                .into_any_element(),
                            None => div()
                                .id(("rec-group-off", gi))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(m.off_slide)
                                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.transcript.off_slide_title).build(window, cx))
                                .into_any_element(),
                        })
                        .child(
                            h_flex()
                                .id(("rec-group-time", gi))
                                .gap_0p5()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .cursor(CursorStyle::PointingHand)
                                .child(Icon::new(IconName::Play).xsmall())
                                .child(format_clock(start))
                                .on_click(cx.listener(move |this, _, window, cx| this.play_from(start, window, cx))),
                        );
                    let lines = g.segments.into_iter().map(|s| self.render_line(s, markers, can_mark, cx));
                    v_flex()
                        .gap_1()
                        .when(g.slide == Some(focused), |b| b.pl_2().border_l_2().border_color(theme.primary))
                        .child(head)
                        .children(lines)
                }))
                .into_any_element(),
        }
    }

    fn render_line(&self, s: &TranscriptSegment, markers: &[AlignmentMarker], can_mark: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording;
        let theme = cx.theme().clone();
        let focused = self.focused;
        let marks = line_marks(markers, s, focused);
        let start = s.start;
        let marker = marks.marker.copied();
        let chip = marker.map(|mk| {
            let label = match marker_label(&mk) {
                MarkerLabel::Slide(n) => (m.markers.from_slide)(n),
                MarkerLabel::OffSlide => m.markers.from_here_off.to_string(),
            };
            h_flex()
                .id(("rec-line-marker", s.id as usize))
                .gap_0p5()
                .px_1()
                .rounded_sm()
                .bg(theme.accent)
                .text_xs()
                .child(Icon::new(IconName::MapPin).xsmall())
                .child(mk.slide.map_or_else(|| m.transcript.marker_off.to_string(), |n| format!("p.{n}")))
                .tooltip(move |window, cx| Tooltip::new((es_i18n::msg().recording.transcript.marker_title)(&label)).build(window, cx))
        });
        let active = self.active == Some(s.id);
        let bounds = self.active_bounds.clone();
        let main = h_flex()
            .id(("rec-line", s.id as usize))
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_start()
            .rounded_sm()
            .when(active, |row| {
                row.relative().bg(theme.accent).child(
                    canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full(),
                )
            })
            .cursor(CursorStyle::PointingHand)
            .child(div().flex_none().w(px(44.)).text_xs().text_color(theme.muted_foreground).child(format_clock(start)))
            .child(h_flex().flex_1().min_w_0().flex_wrap().gap_1().children(chip).child(div().text_sm().child(s.text.clone())))
            .tooltip(move |window, cx| Tooltip::new((es_i18n::msg().recording.transcript.play_from)(&format_clock(start))).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.play_from(start, window, cx)));
        let actions = can_mark.then(|| {
            let panel = cx.entity().downgrade();
            let items = line_menu(marker.as_ref());
            let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                let mut menu = menu;
                let m = &es_i18n::msg().recording;
                for item in &items {
                    let panel = panel.clone();
                    menu = match item {
                        LineMenuItem::PlayFromHere => menu.item(PopupMenuItem::new(m.transcript.play_from_here).on_click(move |_, window, cx| {
                            let _ = panel.update(cx, |this, cx| this.play_from(start, window, cx));
                        })),
                        LineMenuItem::MarkOff => menu.item(PopupMenuItem::new(m.markers.from_here_off).on_click(move |_, window, cx| {
                            let _ = panel.update(cx, |this, cx| this.mark(MarkerAction::Add { t: start, slide: None }, window, cx));
                        })),
                        LineMenuItem::RemoveMarker(_) => {
                            let t = marker.map_or(start, |mk| mk.t);
                            menu.item(PopupMenuItem::new(m.transcript.remove_marker).on_click(move |_, window, cx| {
                                let _ = panel.update(cx, |this, cx| this.mark(MarkerAction::Remove { t }, window, cx));
                            }))
                        }
                    };
                }
                menu
            };
            h_flex()
                .flex_none()
                .gap_0p5()
                .when(marks.mark_here, |row| {
                    row.child(
                        Button::new(("rec-mark", s.id as usize))
                            .xsmall()
                            .ghost()
                            .label((m.markers.from_slide)(focused))
                            .tooltip((m.transcript.mark_title)(focused))
                            .on_click(cx.listener(move |this, _, window, cx| this.mark(MarkerAction::Add { t: start, slide: Some(focused) }, window, cx))),
                    )
                })
                .child(
                    Button::new(("rec-line-menu", s.id as usize))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Ellipsis)
                        .tooltip((m.transcript.sentence_menu)(&format_clock(start)))
                        .dropdown_menu(menu),
                )
        });
        h_flex().w_full().gap_1().items_start().child(main).children(actions).into_any_element()
    }
}

impl Render for RecordingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected(cx);
        let list = self.render_list(selected.as_ref().map(|s| s.id.as_str()), cx);
        let detail = selected.as_ref().map(|info| self.render_detail(info, window, cx));
        let notice = self.asr.read(cx).render_notice(cx);
        let uploads = self.render_uploads(cx);
        v_flex()
            .size_full()
            .child(self.render_toolbar(cx))
            .when(self.settings_open, |p| p.child(div().flex_none().px_3().pb_2().child(self.asr.clone())))
            .children(notice.map(|n| div().flex_none().px_3().pb_2().child(n)))
            .children(uploads)
            .child(div().id("rec-list").flex_none().max_h(relative(0.4)).overflow_y_scroll().pb_2().child(list))
            .children(detail.map(|d| div().flex_1().min_h_0().child(d)))
    }
}

/// The recording's language: "한국어", or "자동 감지 (영어)".
fn language_text(info: &RecordingInfo) -> String {
    let m = &es_i18n::msg().recording;
    match recording_language_label(info) {
        LanguageLabel::Language(l) => match l {
            es_core::types::RecordingLanguage::Ko => m.languages.ko.into(),
            es_core::types::RecordingLanguage::En => m.languages.en.into(),
            es_core::types::RecordingLanguage::Auto => m.languages.auto.into(),
        },
        LanguageLabel::AutoDetected(code) => (m.auto_detected)((m.detected_languages)(&code).unwrap_or(&code)),
    }
}

fn status_badge(info: &RecordingInfo, cx: &App) -> AnyElement {
    let m = &es_i18n::msg().recording.status;
    let s = recording_status(info);
    let text = match s.text {
        StatusText::Recording => m.recording.to_string(),
        StatusText::Paused => m.paused.to_string(),
        StatusText::Converting => m.converting.to_string(),
        StatusText::Error => m.error.to_string(),
        StatusText::Queued => m.queued.to_string(),
        StatusText::Transcribing => m.transcribing.to_string(),
        StatusText::TranscribingPercent(n) => (m.transcribing_percent)(n),
        StatusText::Transcribed => m.transcribed.to_string(),
        StatusText::TranscriptFailed => m.transcript_failed.to_string(),
        StatusText::NotTranscribed => m.not_transcribed.to_string(),
    };
    let title = s.title.map(|t| match t {
        StatusTitle::Converting => m.converting_title.to_string(),
        StatusTitle::Queued => m.queued_title.to_string(),
        StatusTitle::Error(e) => e,
    });
    let icon = s.icon.map(|i| match i {
        StatusIcon::Live => IconName::Circle,
        StatusIcon::Paused => IconName::Pause,
        StatusIcon::Waiting => IconName::Hourglass,
        StatusIcon::Warning => IconName::TriangleAlert,
        StatusIcon::Done => IconName::Check,
    });
    badge(text, s.tone, icon, title, SharedString::from(format!("rec-status-{}", info.id)), cx)
}

fn badge(text: String, tone: Tone, icon: Option<IconName>, title: Option<String>, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let color = match tone {
        Tone::Live | Tone::Error => theme.danger,
        Tone::Running => theme.info,
        Tone::Ok => theme.success,
        Tone::Warn => theme.warning,
        Tone::Muted => theme.muted_foreground,
    };
    h_flex()
        .id(id)
        .gap_0p5()
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(color.opacity(0.4))
        .text_xs()
        .text_color(color)
        .children(icon.map(|i| Icon::new(i).xsmall()))
        .child(text)
        .when_some(title, |b, t| b.tooltip(move |window, cx| Tooltip::new(t.clone()).build(window, cx)))
        .into_any_element()
}

fn slide_chip(slide: u32, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div().px_1p5().rounded_sm().bg(theme.secondary).text_xs().font_weight(FontWeight::MEDIUM).child(format!("p.{slide}"))
}

fn progress_bar(fraction: f64, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div().w_full().h(px(3.)).rounded_full().bg(theme.muted).child(div().h_full().rounded_full().w(relative(fraction.clamp(0., 1.) as f32)).bg(theme.primary))
}
