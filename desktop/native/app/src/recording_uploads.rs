//! Recording files being uploaded ("녹음 파일 올리기"; web/src/lib/recording/uploads.ts; DESIGN §22): picked in the
//! 녹음 tab, sent one after another on a thread of their own (they are large), their progress shown in the tab with a
//! cancel button. The list and the toasts are es_core::recording::uploads'.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use es_api::{ApiError, Client};
use es_core::recording::labels::{FileProblem, max_upload_size};
use es_core::recording::uploads::{PickedFile, UploadList, UploadOutcome, UploadResult, UploadSettings, upload_outcome};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

/// An upload finished: the lecture's recordings changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadsChanged(pub String);

enum Msg {
    Progress(u64, f64),
    Done(u64, Box<es_api::Result<es_core::types::RecordingInfo>>),
}

pub struct RecordingUploads {
    client: Arc<Client>,
    pub list: UploadList,
    canceled: HashMap<u64, Arc<AtomicBool>>,
}

impl EventEmitter<UploadsChanged> for RecordingUploads {}

impl RecordingUploads {
    pub fn new(client: Arc<Client>) -> Self {
        RecordingUploads { client, list: UploadList::default(), canceled: HashMap::new() }
    }

    /// Upload the files `paths` to the lecture `doc_id` (titled `doc_title`) with the device's recording settings.
    pub fn upload(&mut self, doc_id: &str, doc_title: &str, paths: Vec<PathBuf>, settings: UploadSettings, window: &mut Window, cx: &mut Context<Self>) {
        let picked: Vec<(PickedFile, PathBuf)> = paths
            .into_iter()
            .filter_map(|p| {
                let name = p.file_name()?.to_string_lossy().to_string();
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                Some((PickedFile { name, mime: String::new(), size }, p))
            })
            .collect();
        let files: Vec<PickedFile> = picked.iter().map(|(f, _)| f.clone()).collect();
        let plan = self.list.add_files(doc_id, &files);
        let m = &es_i18n::msg().recording.files;
        for (file, problem) in &plan.refused {
            let text = match problem {
                FileProblem::NotAudio => (m.not_audio)(&file.name),
                FileProblem::Empty => (m.empty)(&file.name),
                FileProblem::TooLarge => (m.too_large)(&file.name, &max_upload_size()),
            };
            window.push_notification(Notification::error(text), cx);
        }
        if plan.accepted.is_empty() {
            cx.notify();
            return;
        }
        // The accepted files, by upload id, with their paths (a name can come twice: matched in order).
        let mut left = picked;
        let jobs: Vec<(u64, String, PathBuf)> = plan
            .accepted
            .iter()
            .filter_map(|(id, file)| {
                let at = left.iter().position(|(f, _)| f == file)?;
                let (f, path) = left.remove(at);
                Some((*id, f.name, path))
            })
            .collect();
        for (id, _, _) in &jobs {
            self.canceled.insert(*id, Arc::new(AtomicBool::new(false)));
        }
        let flags: Vec<Arc<AtomicBool>> = jobs.iter().map(|(id, _, _)| self.canceled[id].clone()).collect();
        let (tx, mut rx) = mpsc::unbounded::<Msg>();
        let (client, doc) = (self.client.clone(), doc_id.to_string());
        let _ = std::thread::Builder::new().name("recording-upload".into()).spawn(move || {
            for ((id, name, path), canceled) in jobs.into_iter().zip(flags) {
                if canceled.load(Ordering::Relaxed) {
                    let _ = tx.unbounded_send(Msg::Done(id, Box::new(Err(ApiError::Transport("canceled".into())))));
                    continue;
                }
                let mut last = -1.;
                let mut on_progress = |done: u64, total: u64| {
                    let f = if total > 0 { done as f64 / total as f64 } else { 0. };
                    if f - last >= 0.01 || done == total {
                        last = f;
                        let _ = tx.unbounded_send(Msg::Progress(id, f));
                    }
                    !canceled.load(Ordering::Relaxed)
                };
                let result = client.upload_recording(&doc, &path, &name, Some(settings.language), settings.model.as_deref(), &mut on_progress);
                let _ = tx.unbounded_send(Msg::Done(id, Box::new(result)));
            }
        });
        cx.notify();
        let (doc_id, doc_title) = (doc_id.to_string(), doc_title.to_string());
        cx.spawn_in(window, async move |this, cx| {
            while let Some(msg) = rx.next().await {
                let go_on = this.update_in(cx, |this, window, cx| {
                    match msg {
                        Msg::Progress(id, f) => {
                            this.list.progress(id, f);
                        }
                        Msg::Done(id, result) => this.done(id, &doc_id, &doc_title, *result, window, cx),
                    }
                    cx.notify();
                });
                if go_on.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn done(&mut self, id: u64, doc_id: &str, doc_title: &str, result: es_api::Result<es_core::types::RecordingInfo>, window: &mut Window, cx: &mut Context<Self>) {
        let canceled = self.canceled.remove(&id).is_some_and(|c| c.load(Ordering::Relaxed));
        let Some(upload) = self.list.finish(id) else { return };
        let outcome = match &result {
            Ok(_) => UploadResult::Created,
            Err(_) if canceled => UploadResult::Aborted,
            Err(ApiError::Status { status, .. }) => UploadResult::Http(*status),
            Err(_) => UploadResult::Other,
        };
        let m = &es_i18n::msg().recording.uploads;
        let toast = match upload_outcome(&upload.name, outcome) {
            UploadOutcome::Uploaded { title } => Notification::success((m.uploaded)(&title, doc_title)),
            UploadOutcome::Canceled => Notification::info((m.canceled)(&upload.name)),
            UploadOutcome::TooLarge => Notification::error((m.too_large)(&upload.name)),
            UploadOutcome::Failed => {
                let error = result.as_ref().err().map(|e| e.to_string()).unwrap_or_default();
                Notification::error((m.failed)(&upload.name, &error))
            }
        };
        window.push_notification(toast, cx);
        cx.emit(UploadsChanged(doc_id.to_string()));
    }

    /// The cancel button of an upload.
    pub fn cancel(&mut self, id: u64) {
        if let Some(flag) = self.canceled.get(&id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}
