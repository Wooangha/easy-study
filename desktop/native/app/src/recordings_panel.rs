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
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::asr_settings::{AsrPanel, AsrPanelEvent};
use crate::notes::ui::{self, Tone as BtnTone};
use crate::palette::tokens;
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

    /// `.rec-upload`: the files of this lecture being uploaded — name, percent, cancel, progress.
    fn render_uploads(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let rows: Vec<(u64, String, f64)> = self.uploads.read(cx).list.of_doc(&self.doc.id).map(|u| (u.id, u.name.clone(), u.fraction)).collect();
        if rows.is_empty() {
            return None;
        }
        let uploads = self.uploads.downgrade();
        Some(
            v_flex()
                .flex_none()
                .gap(px(8.))
                .children(rows.into_iter().map(|(id, name, fraction)| {
                    let uploads = uploads.clone();
                    v_flex()
                        .gap(px(5.))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(t.border)
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .child(Icon::new(IconName::Upload).size(px(15.)))
                                .child(div().flex_1().min_w_0().truncate().child(name))
                                .child(div().text_size(px(12.)).text_color(t.muted).child(format!("{}%", (fraction * 100.).round())))
                                .child(ui::tiny_button(("rec-upload-cancel", id as usize), None, es_i18n::msg().common.cancel, &t).on_click(move |_, _, cx| {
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

    /// `.notes-toolbar.rec-toolbar`: 녹음 시작 (or the running recording's chip), 녹음 파일 올리기, 설정, 새로고침.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording;
        let t = tokens(cx);
        let extra = ui::extra(cx);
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
                let hover = t.surface_2;
                h_flex()
                    .id("rec-live-chip")
                    .flex_none()
                    .h(px(24.))
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(extra.rec)
                    .bg(t.surface)
                    .text_color(extra.rec)
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.bg(hover))
                    .child(div().flex_none().size(px(10.)).rounded_full().bg(if paused { t.warn } else { extra.rec }))
                    .child(format!("{state} {}", format_clock(snap.seconds)))
                    .tooltip(ui::tip(m.panel.live_chip_title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(rid) = rid.clone() {
                            this.pick(rid, cx);
                        }
                    }))
                    .into_any_element()
            }
            _ => {
                let elsewhere = here == RecorderHere::Elsewhere;
                let enabled = !elsewhere && snap.phase != es_core::recording::recorder::RecorderPhase::Starting;
                ui::small_button("rec-panel-start", Some(IconName::Mic), Some(m.panel.start.into()), BtnTone::Accent, enabled, &t)
                    .tooltip(ui::tip(if elsewhere { m.panel.recording_elsewhere } else { m.panel.start_title }))
                    .when(enabled, |b| b.on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingsPanelEvent::Start))))
                    .into_any_element()
            }
        };
        let no_ffmpeg = es_core::recording::panel::upload_disabled(self.asr.read(cx).status().map(|s| s.ffmpeg_available));
        ui::toolbar(&t)
            .child(record)
            .child(
                ui::small_button("rec-upload", Some(IconName::Upload), Some(m.panel.upload.into()), BtnTone::Plain, !no_ffmpeg, &t)
                    .tooltip(ui::tip(if no_ffmpeg { m.panel.upload_no_ffmpeg } else { m.panel.upload_title }))
                    .when(!no_ffmpeg, |b| b.on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingsPanelEvent::Upload)))),
            )
            .child(div().flex_1())
            .child(
                ui::small_button(
                    "rec-settings",
                    Some(IconName::Settings),
                    Some(es_i18n::msg().settings.title.into()),
                    if self.settings_open { BtnTone::Active } else { BtnTone::Plain },
                    true,
                    &t,
                )
                .tooltip(ui::tip(m.panel.settings_title))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_open = !this.settings_open;
                    cx.notify();
                })),
            )
            .child(
                ui::small_button("rec-refresh", Some(IconName::RefreshCw), None, BtnTone::Plain, true, &t)
                    .tooltip(ui::tip(m.panel.refresh))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    /// `.rec-list`: a bordered row per recording — its kind, title, status and when; the selected one in the accent.
    fn render_list(&self, selected: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg();
        let t = tokens(cx);
        if let Some(error) = self.list.error() {
            return h_flex()
                .items_start()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(t.danger_soft)
                .text_color(t.danger)
                .text_size(px(13.))
                .child(Icon::new(IconName::TriangleAlert).size(px(15.)).flex_none().mt(px(2.)))
                .child(div().flex_1().min_w_0().child((m.recording.panel.list_failed)(error)))
                .child(
                    ui::small_button("rec-list-retry", None, Some(m.common.retry.into()), BtnTone::Plain, true, &t).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
                .into_any_element();
        }
        let Some(list) = self.list.list() else {
            return ui::quiet(m.main.loading, &t).into_any_element();
        };
        if list.is_empty() {
            if self.uploads.read(cx).list.of_doc(&self.doc.id).next().is_some() {
                return div().into_any_element();
            }
            return self.render_empty(cx).into_any_element();
        }
        let feeds = self.feeds.read(cx);
        v_flex()
            .gap(px(4.))
            .children(list.iter().enumerate().map(|(i, listed)| {
                let on = selected == Some(listed.id.as_str());
                let fresh = if on { feeds.snapshot(&self.doc.id, &listed.id).and_then(|f| f.info.clone()) } else { None };
                let r = fresh.unwrap_or_else(|| listed.clone());
                let rid = r.id.clone();
                let duration = duration_line(&r);
                let mut sub = format!("{} {} · {}", es_i18n::format_date(&r.created_at), es_i18n::format_time(&r.created_at), duration.total);
                if let Some(d) = &duration.transcribed {
                    sub = format!("{} {} · {}", es_i18n::format_date(&r.created_at), es_i18n::format_time(&r.created_at), (m.recording.duration_live)(&duration.total, d));
                }
                if r.language == es_core::types::RecordingLanguage::Auto && r.detected_language.is_some() {
                    sub.push_str(&format!(" · {}", language_text(&r)));
                }
                let fraction = (r.status == es_core::types::RecordingStatus::Ready && r.transcript_status == TranscriptStatus::Running)
                    .then(|| transcript_fraction(&r))
                    .flatten();
                let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
                v_flex()
                    .id(("rec-row", i))
                    .w_full()
                    .gap(px(3.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(9.))
                    .border_1()
                    .cursor(CursorStyle::PointingHand)
                    .map(|row| if on { row.border_color(t.accent).bg(t.accent_soft) } else { row.border_color(t.border).bg(t.surface).hover(move |s| s.bg(hover_bg).border_color(hover_border)) })
                    .child(
                        h_flex()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(Icon::new(if r.source == RecordingSource::Live { IconName::Mic } else { IconName::Upload }).size(px(15.)))
                            .child(div().min_w_0().truncate().child(r.title.clone())),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_x(px(8.))
                            .gap_y(px(4.))
                            .child(status_badge(&r, cx))
                            .child(div().text_size(px(12.)).text_color(t.muted).child(sub)),
                    )
                    .when_some(fraction, |row, f| row.child(progress_bar(f, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(rid.clone(), cx)))
            }))
            .into_any_element()
    }

    /// `.rec-empty`: no recording yet — what 녹음 시작 and 녹음 파일 올리기 do, and the tips.
    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording.panel;
        let t = tokens(cx);
        let (before, between, after) = m.empty_body;
        let bold = |icon: IconName, text: &'static str| {
            h_flex().flex_none().gap(px(3.)).font_weight(FontWeight::BOLD).text_color(t.text).child(Icon::new(icon).size(px(15.))).child(text)
        };
        v_flex()
            .gap(px(8.))
            .pt(px(18.))
            .px(px(8.))
            .pb(px(12.))
            .items_center()
            .text_center()
            .text_color(t.text_2)
            .child(Icon::new(IconName::Mic).size(px(39.)).text_color(t.text_2))
            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.text).child(m.empty_title))
            .child(
                h_flex()
                    .max_w(px(440.))
                    .flex_wrap()
                    .justify_center()
                    .child(before)
                    .child(bold(IconName::Mic, m.start))
                    .child(between)
                    .child(bold(IconName::Upload, m.upload))
                    .child(after),
            )
            .child(ui::tips(
                [
                    (IconName::MessageCircle, m.tip_ask.into()),
                    (IconName::GalleryVerticalEnd, m.tip_slides.into()),
                    (IconName::Play, m.tip_replay.into()),
                    (IconName::Lock, m.tip_local.into()),
                ],
                &t,
            ))
    }

    /// `.rec-detail`: the selected recording — its head, its badges, notes, markers, 현재 슬라이드 | 전체, the transcript
    /// and the player.
    fn render_detail(&mut self, info: &RecordingInfo, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording;
        let t = tokens(cx);
        let feed = self.feeds.read(cx).snapshot(&self.doc.id, &info.id).cloned();
        let segments: Vec<TranscriptSegment> = feed.as_ref().map(|f| f.segments.clone()).unwrap_or_default();
        let aligning = feed.as_ref().is_some_and(|f| f.aligning);
        let live = is_live(info.status);
        let markers: Vec<AlignmentMarker> = self.markers.markers().to_vec();

        // The head: the title (or its name field), "AI 정밀 정렬", the menu.
        let title: AnyElement = match &self.renaming {
            Some(input) => div().flex_1().child(Input::new(input).small()).into_any_element(),
            None => div().flex_1().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::BOLD).text_color(t.text).child(info.title.clone()).into_any_element(),
        };
        let align = align_button(info, aligning);
        let align_on = align == AlignButton::Ready;
        let align_btn = ui::small_button(
            "rec-align",
            Some(if align == AlignButton::Aligning { IconName::Hourglass } else { IconName::Bot }),
            Some(if align == AlignButton::Aligning { m.detail.aligning } else { m.detail.align }.into()),
            if self.ai_open { BtnTone::Active } else { BtnTone::Plain },
            align_on,
            &t,
        )
        .tooltip(ui::tip(match align {
            AlignButton::Ready => m.detail.align_title,
            AlignButton::Aligning => m.detail.aligning_title,
            AlignButton::AfterTranscript => m.detail.align_after_transcript,
        }))
        .when(align_on, |b| {
            b.on_click(cx.listener(|this, _, _, cx| {
                this.ai_open = !this.ai_open;
                cx.notify();
            }))
        });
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
            .flex_none()
            .gap(px(8.))
            .pt(px(8.))
            .px(px(12.))
            .pb(px(2.))
            .child(title)
            .child(align_btn)
            .child(Button::new("rec-menu").xsmall().outline().icon(IconName::Ellipsis).tooltip((m.detail.menu)(&info.title)).dropdown_menu(menu));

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
            .flex_none()
            .flex_wrap()
            .gap_x(px(8.))
            .gap_y(px(4.))
            .pt(px(2.))
            .px(px(12.))
            .pb(px(6.))
            .child(status_badge(info, cx))
            .children(alignment)
            .when(info.has_manual_markers, |row| row.child(badge(m.detail.manual_markers.into(), Tone::Muted, Some(IconName::MapPin), None, "rec-manual", cx)))
            .child(div().text_size(px(12.)).text_color(t.muted).child(format!("{} · {}", language_text(info), info.model)));

        let mut detail = v_flex().flex_none().w_full().child(head).child(meta);
        if let Some(error) = &info.error {
            detail = detail.child(div().px(px(12.)).pb(px(6.)).child(ui::msg_error(None, error.clone(), &t)));
        }
        if self.ai_open && !aligning {
            detail = detail.child(self.render_ai_form(cx));
        }
        if info.has_manual_markers && markers.is_empty() {
            detail = detail.child(div().px(px(12.)).pb(px(6.)).child(ui::msg_note(Some(IconName::MapPin), m.detail.markers_elsewhere, &t)));
        }
        if !markers.is_empty() {
            detail = detail.child(self.render_marker_chips(&markers, window, cx));
        }

        // `.rec-transcript-bar`: "현재 슬라이드 (p.N)" | "전체", and the number of sentences.
        let mode = self.mode;
        detail = detail.child(
            h_flex()
                .flex_none()
                .gap(px(8.))
                .pt(px(4.))
                .px(px(12.))
                .pb(px(8.))
                .border_b_1()
                .border_color(t.border)
                .child(
                    ui::segmented(&t)
                        .child(
                            ui::segment("rec-mode-current", (m.detail.current_slide)(self.focused), mode == TranscriptMode::Current, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.set_mode(TranscriptMode::Current, cx))),
                        )
                        .child(ui::segment("rec-mode-all", m.detail.all, mode == TranscriptMode::All, &t).on_click(cx.listener(|this, _, _, cx| this.set_mode(TranscriptMode::All, cx)))),
                )
                .when(!segments.is_empty(), |row| row.child(div().text_size(px(12.)).text_color(t.muted).child((m.detail.sentences)(segments.len())))),
        );
        let error = feed.as_ref().and_then(|f| f.error.clone()).map(|error| ui::inline_error((m.detail.transcript_failed)(&error), &t).mb(px(8.)));
        let loaded = feed.as_ref().is_none_or(|f| f.loaded);
        let transcript = if loaded {
            self.render_transcript(&segments, live, &markers, can_mark(&segments, aligning, info), cx)
        } else {
            ui::quiet(es_i18n::msg().main.loading, &t).into_any_element()
        };
        let player_row = match self.player.as_ref().map(|(p, _)| p.clone()) {
            Some(player) => {
                let d = &m.detail;
                let toggle = |id: &'static str, label: &'static str, title: &'static str, on: bool| {
                    Checkbox::new(id).small().label(label).checked(on).tooltip(title).text_size(px(12.)).text_color(t.text_2)
                };
                let toggles = vec![
                    toggle("rec-follow", d.follow, d.follow_title, self.prefs.follow).on_click(cx.listener(|this, on: &bool, _, cx| this.set_follow(*on, cx))).into_any_element(),
                    toggle("rec-replay", d.replay, d.replay_title, self.prefs.replay).on_click(cx.listener(|this, on: &bool, _, cx| this.set_replay(*on, cx))).into_any_element(),
                ];
                player.update(cx, |p, cx| p.render_controls(toggles, window, cx))
            }
            None => div().text_size(px(12.)).text_color(t.muted).child(if player_preparing(info) { m.detail.preparing } else { m.detail.no_playable_file }).into_any_element(),
        };
        self.keep_active_in_view();
        v_flex()
            .size_full()
            .border_t_1()
            .border_color(t.border)
            .child(detail)
            .child(
                div()
                    .id("rec-transcript")
                    .flex_1()
                    .min_h_0()
                    .pt(px(8.))
                    .px(px(12.))
                    .pb(px(16.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(error)
                    .child(transcript),
            )
            .child(div().flex_none().px(px(12.)).py(px(8.)).border_t_1().border_color(t.border).bg(t.surface).child(player_row))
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

    /// `.rec-markers`: "구간 표시" and a warn chip per marker (its time and slide play from it; × takes it away).
    fn render_marker_chips(&self, markers: &[AlignmentMarker], _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording;
        let t = tokens(cx);
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x(px(6.))
            .gap_y(px(4.))
            .px(px(12.))
            .pb(px(6.))
            .child(div().text_size(px(12.)).text_color(t.muted).child(if self.markers.pending() { m.detail.markers_realigning } else { m.detail.markers }))
            .children(markers.iter().enumerate().map(|(i, mk)| {
                let label = match marker_label(mk) {
                    MarkerLabel::Slide(n) => (m.markers.to_slide)(n),
                    MarkerLabel::OffSlide => m.markers.to_off.to_string(),
                };
                let at = mk.t;
                h_flex()
                    .items_stretch()
                    .rounded_full()
                    .border_1()
                    .border_color(t.warn)
                    .bg(t.warn_soft)
                    .text_color(t.warn)
                    .text_size(px(11.5))
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("rec-marker", i))
                            .pl(px(8.))
                            .pr(px(6.))
                            .py(px(1.))
                            .cursor(CursorStyle::PointingHand)
                            .child(format!("{} {label}", format_clock(at)))
                            .tooltip(ui::tip(m.transcript.play_from_here))
                            .on_click(cx.listener(move |this, _, window, cx| this.play_from(at, window, cx))),
                    )
                    .child(
                        div()
                            .id(("rec-marker-x", i))
                            .px(px(7.))
                            .py(px(1.))
                            .border_l_1()
                            .border_color(t.warn)
                            .font_weight(FontWeight::BOLD)
                            .cursor(CursorStyle::PointingHand)
                            .child("×")
                            .tooltip(ui::tip(m.transcript.remove_marker))
                            .on_click(cx.listener(move |this, _, window, cx| this.mark(MarkerAction::Remove { t: at }, window, cx))),
                    )
            }))
    }

    /// `.rec-ai`: what AI 정밀 정렬 does, the LLM to run it on and 시작.
    fn render_ai_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording.ai_align;
        let t = tokens(cx);
        let available: Vec<&ProviderInfo> = self.providers.iter().filter(|p| p.available).collect();
        let chosen = self
            .ai_provider
            .as_deref()
            .and_then(|id| available.iter().copied().find(|p| p.id == id))
            .or_else(|| ai_align_provider(&self.providers, self.choice.as_deref()));
        let (before, after) = m.intro;
        let mut form = v_flex()
            .flex_none()
            .gap(px(6.))
            .mx(px(12.))
            .mb(px(8.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(t.surface_2)
            .child(h_flex().flex_wrap().text_size(px(12.)).text_color(t.text_2).child(before).child(Icon::new(IconName::MapPin).size(px(13.))).child(after));
        if available.is_empty() {
            return form
                .child(h_flex().gap(px(4.)).text_size(px(13.)).text_color(t.warn).child(Icon::new(IconName::TriangleAlert).size(px(14.))).child(m.no_llm))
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
        let enabled = !self.ai_busy && chosen.is_some();
        let (accent, accent_strong) = (t.accent, t.accent_strong);
        form = form.child(
            h_flex()
                .flex_wrap()
                .gap(px(8.))
                .child(picker)
                .child(
                    h_flex()
                        .id("rec-ai-start")
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(8.))
                        .bg(accent)
                        .text_color(t.accent_contrast)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if self.ai_busy { m.starting } else { m.start })
                        .map(|b| {
                            if enabled {
                                b.cursor_pointer().hover(move |s| s.bg(accent_strong)).on_click(cx.listener(|this, _, window, cx| this.start_ai_align(window, cx)))
                            } else {
                                b.opacity(0.5)
                            }
                        }),
                )
                .children(model.map(|text| div().text_size(px(12.)).text_color(t.muted).child(text))),
        );
        form.into_any_element()
    }

    /// `.tr-list`: the lines in groups by the slide they were said on (or the focused slide's, or what to do instead).
    fn render_transcript(&self, segments: &[TranscriptSegment], live: bool, markers: &[AlignmentMarker], can_mark: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording.transcript;
        let t = tokens(cx);
        let focused = self.focused;
        match transcript_view(segments, self.mode, focused, self.doc.page_count, live) {
            TranscriptView::Empty { live } => {
                div().py(px(18.)).px(px(4.)).text_center().text_color(t.muted).child(if live { m.empty_live } else { m.empty }).into_any_element()
            }
            TranscriptView::NoneOnSlide { prev, next, next_label } => v_flex()
                .py(px(18.))
                .px(px(4.))
                .gap(px(10.))
                .items_center()
                .text_color(t.muted)
                .child(h_flex().gap(px(6.)).child(slide_chip(focused, false, cx)).child(if live { m.nothing_on_slide_yet } else { m.nothing_on_slide }))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            ui::small_button("rec-prev-slide", Some(IconName::ChevronLeft), Some(format!("p.{}", focused.saturating_sub(1).max(1)).into()), BtnTone::Plain, prev.is_some(), &t)
                                .when_some(prev, |b, p| b.on_click(cx.listener(move |_, _, _, cx| cx.emit(RecordingsPanelEvent::GoTo(p))))),
                        )
                        .child(
                            ui::small_button("rec-next-slide", None, Some(format!("p.{next_label}").into()), BtnTone::Plain, next.is_some(), &t)
                                .child(Icon::new(IconName::ChevronRight).size(px(14.)))
                                .when_some(next, |b, n| b.on_click(cx.listener(move |_, _, _, cx| cx.emit(RecordingsPanelEvent::GoTo(n))))),
                        ),
                )
                .into_any_element(),
            TranscriptView::Groups(groups) => v_flex()
                .gap(px(10.))
                .children(groups.into_iter().enumerate().map(|(gi, g)| {
                    let start = g.start;
                    let (hover_bg, hover_fg) = (t.surface_2, t.text);
                    let head = h_flex()
                        .gap(px(8.))
                        .mb(px(2.))
                        .py(px(2.))
                        .child(match g.slide {
                            Some(slide) => div()
                                .id(("rec-group-slide", gi))
                                .cursor(CursorStyle::PointingHand)
                                .child(slide_chip(slide, slide == focused, cx))
                                .tooltip(ui::tip(m.go_to_slide))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(RecordingsPanelEvent::GoTo(slide))))
                                .into_any_element(),
                            None => div()
                                .id(("rec-group-off", gi))
                                .px(px(8.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(t.surface_3)
                                .text_color(t.muted)
                                .text_size(px(11.))
                                .font_weight(FontWeight::BOLD)
                                .child(m.off_slide)
                                .tooltip(ui::tip(m.off_slide_title))
                                .into_any_element(),
                        })
                        .child(
                            h_flex()
                                .id(("rec-group-time", gi))
                                .gap(px(2.))
                                .px(px(4.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .text_size(px(11.))
                                .text_color(t.muted)
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                .child(Icon::new(IconName::Play).size(px(11.)))
                                .child(format_clock(start))
                                .on_click(cx.listener(move |this, _, window, cx| this.play_from(start, window, cx))),
                        );
                    let lines = g.segments.into_iter().map(|s| self.render_line(s, markers, can_mark, cx));
                    v_flex().child(head).children(lines)
                }))
                .into_any_element(),
        }
    }

    /// `.tr-seg`: a line's time and text (a click plays from it), its marker, and — under the pointer or while it
    /// plays — "여기부터 p.N" and its menu.
    fn render_line(&self, s: &TranscriptSegment, markers: &[AlignmentMarker], can_mark: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording;
        let t = tokens(cx);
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
                .flex_none()
                .gap(px(2.))
                .px(px(6.))
                .rounded_full()
                .bg(t.warn_soft)
                .text_color(t.warn)
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .child(Icon::new(IconName::MapPin).size(px(11.)))
                .child(mk.slide.map_or_else(|| m.transcript.marker_off.to_string(), |n| format!("p.{n}")))
                .tooltip(ui::tip((m.transcript.marker_title)(&label)))
        });
        let active = self.active == Some(s.id);
        let bounds = self.active_bounds.clone();
        let group: SharedString = format!("rec-seg-{}", s.id).into();
        let main = h_flex()
            .id(("rec-line", s.id as usize))
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .items_start()
            .px(px(6.))
            .py(px(3.))
            .when(active, |row| {
                row.relative().child(canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            })
            .cursor(CursorStyle::PointingHand)
            .child(
                div()
                    .flex_none()
                    .w(px(38.))
                    .pt(px(3.))
                    .text_size(px(11.))
                    .map(|d| if active { d.text_color(t.accent).font_weight(FontWeight::BOLD) } else { d.text_color(t.muted) })
                    .child(format_clock(start)),
            )
            .child(h_flex().flex_1().min_w_0().flex_wrap().gap(px(5.)).children(chip).child(div().text_size(px(13.5)).line_height(px(21.6)).text_color(t.text).child(s.text.clone())))
            .tooltip(ui::tip((m.transcript.play_from)(&format_clock(start))))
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
            let warn = t.warn;
            h_flex()
                .flex_none()
                .gap(px(2.))
                .pt(px(2.))
                .pr(px(2.))
                .when(!active, |a| a.invisible().group_hover(group.clone(), |s| s.visible()))
                .when(marks.mark_here, |row| {
                    row.child(
                        div()
                            .id(("rec-mark", s.id as usize))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface)
                            .text_color(t.warn)
                            .text_size(px(11.))
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .hover(move |s| s.border_color(warn))
                            .child((m.markers.from_slide)(focused))
                            .tooltip(ui::tip((m.transcript.mark_title)(focused)))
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
        let hover = t.surface_2;
        h_flex()
            .id(("rec-seg", s.id as usize))
            .group(group.clone())
            .w_full()
            .items_start()
            .rounded(px(7.))
            .map(|row| if active { row.bg(t.accent_soft) } else { row.hover(move |s| s.bg(hover)) })
            .child(main)
            .children(actions)
            .into_any_element()
    }
}

impl Render for RecordingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let selected = self.selected(cx);
        let list = self.render_list(selected.as_ref().map(|s| s.id.as_str()), cx);
        let detail = selected.as_ref().map(|info| self.render_detail(info, window, cx));
        let notice = self.asr.read(cx).render_notice(cx);
        let uploads = self.render_uploads(cx);
        // `.rec-top`: the settings, the notice, the uploads and the list, scrolled together under the toolbar.
        let top = v_flex()
            .id("rec-list")
            .flex_none()
            .max_h(relative(if selected.is_some() { 0.46 } else { 1. }))
            .overflow_y_scroll()
            .pt(px(10.))
            .pb(px(10.))
            .px(px(12.))
            .gap(px(8.))
            .when(self.settings_open, |p| p.child(self.asr.clone()))
            .children(notice)
            .children(uploads)
            .child(list);
        v_flex().size_full().bg(t.surface).child(self.render_toolbar(cx)).child(top).children(detail.map(|d| div().flex_1().min_h_0().child(d)))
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

/// `.rec-badge`: a status or alignment pill in its tone's soft color.
fn badge(text: String, tone: Tone, icon: Option<IconName>, title: Option<String>, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let extra = ui::extra(cx);
    let (bg, fg) = match tone {
        Tone::Live => (extra.rec_soft, extra.rec),
        Tone::Error => (t.danger_soft, t.danger),
        Tone::Running => (t.accent_soft, t.accent),
        Tone::Ok => (t.ok_soft, t.ok),
        Tone::Warn => (t.warn_soft, t.warn),
        Tone::Muted => (t.surface_3, t.text_2),
    };
    h_flex()
        .id(id)
        .flex_none()
        .gap(px(3.))
        .px(px(8.))
        .py(px(1.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .children(icon.map(|i| Icon::new(i).size(px(12.))))
        .child(text)
        .when_some(title, |b, title| b.tooltip(ui::tip(title)))
        .into_any_element()
}

/// `.slide-chip` (static); `on` fills it with the accent (the focused slide's group).
fn slide_chip(slide: u32, on: bool, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex_none()
        .px(px(7.))
        .rounded_full()
        .border_1()
        .map(|c| if on { c.border_color(t.accent).bg(t.accent).text_color(t.accent_contrast) } else { c.border_color(t.border).bg(t.surface_2).text_color(t.accent) })
        .text_size(px(11.))
        .line_height(px(17.6))
        .font_weight(FontWeight::BOLD)
        .child(format!("p.{slide}"))
}

/// `.progress`: a 6px track with the accent fill.
fn progress_bar(fraction: f64, cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    div().w_full().h(px(6.)).rounded_full().bg(t.surface_3).overflow_hidden().child(div().h_full().rounded_full().w(relative(fraction.clamp(0., 1.) as f32)).bg(t.accent))
}
