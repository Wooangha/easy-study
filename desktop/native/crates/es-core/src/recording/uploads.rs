//! Recording files being uploaded ("녹음 파일 올리기"; web/src/lib/recording/uploads.ts and the badge of
//! components/recording/RecordingUploads.tsx; DESIGN §22), from the library's lecture menu or the 녹음 tab: the list
//! both show the progress of, what to do with the picked files, and what to say when one ends. The upload itself (POST
//! …/recordings/upload with X-Filename / X-Language / X-Model) is the app's; the texts are es_i18n
//! recording.uploads.* and recording.files.*.

use crate::ink::js_round;
use crate::types::RecordingLanguage;

use super::labels::{FileProblem, recording_file_problem, title_from_file_name};

/// A file picked for upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedFile {
    pub name: String,
    /// Its MIME type ("" when unknown).
    pub mime: String,
    pub size: u64,
}

/// An upload in progress (RecordingUpload).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingUpload {
    pub id: u64,
    pub doc_id: String,
    pub name: String,
    pub size: u64,
    /// 0..1.
    pub fraction: f64,
}

/// What uploading the picked files starts with (uploadRecordingFiles before its loop).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UploadPlan {
    /// The files to send, one after another (they are large), with their upload ids.
    pub accepted: Vec<(u64, PickedFile)>,
    /// The files refused at once, each with an error toast (recording.files.*: notAudio(name), empty(name),
    /// tooLarge(name, max_upload_size())).
    pub refused: Vec<(PickedFile, FileProblem)>,
}

/// The request headers of an upload besides its Content-Type (the file's type, else application/octet-stream) and
/// X-Filename (the name, percent-encoded): the device's recording settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadSettings {
    /// X-Language.
    pub language: RecordingLanguage,
    /// X-Model, when one was chosen (otherwise the server's recommended model).
    pub model: Option<String>,
}

/// How an upload ended (uploadRecordingFiles' toasts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadOutcome {
    /// recording.uploads.uploaded(title, lecture title), a success toast for 6 s; the lecture's recordings changed.
    Uploaded { title: String },
    /// recording.uploads.canceled(name), info.
    Canceled,
    /// The server refused its size (413): recording.uploads.tooLarge(name).
    TooLarge,
    /// recording.uploads.failed(name, the error).
    Failed,
}

/// How a finished request went, for `outcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadResult {
    Created,
    Aborted,
    /// An API error with this HTTP status.
    Http(u16),
    /// Any other failure (the network).
    Other,
}

/// The toast for a finished upload of the file `name`.
pub fn upload_outcome(name: &str, result: UploadResult) -> UploadOutcome {
    match result {
        UploadResult::Created => UploadOutcome::Uploaded { title: title_from_file_name(name) },
        UploadResult::Aborted => UploadOutcome::Canceled,
        UploadResult::Http(413) => UploadOutcome::TooLarge,
        UploadResult::Http(_) | UploadResult::Other => UploadOutcome::Failed,
    }
}

/// The uploads in progress, shared by the lecture rows and the 녹음 tab (the web client's module store).
#[derive(Clone, Debug, PartialEq)]
pub struct UploadList {
    uploads: Vec<RecordingUpload>,
    next_id: u64,
}

impl Default for UploadList {
    fn default() -> Self {
        UploadList { uploads: Vec::new(), next_id: 1 }
    }
}

impl UploadList {
    pub fn uploads(&self) -> &[RecordingUpload] {
        &self.uploads
    }

    /// Files picked for the lecture `doc_id`: the ones the server can take join the list (fraction 0), the others are
    /// refused.
    pub fn add_files(&mut self, doc_id: &str, files: &[PickedFile]) -> UploadPlan {
        let mut plan = UploadPlan::default();
        for file in files {
            match recording_file_problem(&file.name, &file.mime, file.size) {
                Some(problem) => plan.refused.push((file.clone(), problem)),
                None => {
                    let id = self.next_id;
                    self.next_id += 1;
                    plan.accepted.push((id, file.clone()));
                }
            }
        }
        for (id, file) in &plan.accepted {
            self.uploads.push(RecordingUpload { id: *id, doc_id: doc_id.into(), name: file.name.clone(), size: file.size, fraction: 0. });
        }
        plan
    }

    /// The progress of upload `id` (0..1); false when it is not in the list.
    pub fn progress(&mut self, id: u64, fraction: f64) -> bool {
        match self.uploads.iter_mut().find(|u| u.id == id) {
            Some(u) => {
                u.fraction = fraction;
                true
            }
            None => false,
        }
    }

    /// Upload `id` ended (sent, canceled or failed): it leaves the list.
    pub fn finish(&mut self, id: u64) -> Option<RecordingUpload> {
        let at = self.uploads.iter().position(|u| u.id == id)?;
        Some(self.uploads.remove(at))
    }

    /// The uploads of a lecture.
    pub fn of_doc<'a>(&'a self, doc_id: &'a str) -> impl Iterator<Item = &'a RecordingUpload> + 'a {
        self.uploads.iter().filter(move |u| u.doc_id == doc_id)
    }

    /// "녹음 올리는 중 42%" on a lecture while its files upload (RecordingUploadBadge): the share of its bytes sent, in
    /// percent, and the names for the tooltip (one per line); None when nothing uploads. Text: recording.uploadBadge(N).
    pub fn badge<'a>(&'a self, doc_id: &'a str) -> Option<(u32, Vec<&'a str>)> {
        let uploads: Vec<&RecordingUpload> = self.of_doc(doc_id).collect();
        if uploads.is_empty() {
            return None;
        }
        let size: f64 = uploads.iter().fold(0., |n, u| n + u.size as f64);
        let done: f64 = uploads.iter().fold(0., |n, u| n + u.fraction * u.size as f64);
        let pct = if size > 0. { js_round(done / size * 100.) } else { 0. };
        Some((pct as u32, uploads.iter().map(|u| u.name.as_str()).collect()))
    }
}
