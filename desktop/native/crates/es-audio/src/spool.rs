//! The local store of live recordings in files (es_core::recording::store::RecordingStore; the web client's
//! IndexedDB). One folder per recording under the spool root:
//! - `state.json`: its LocalRecording, replaced whole (written to a temporary file, synced, renamed);
//! - `audio.pcm`: the captured audio from offset 0, appended and synced chunk by chunk;
//! - `events.jsonl`: the slide-view events the server has not accepted yet, one per line.
//!
//! What a crash can leave is mended on open: audio written after the last state (`captured` follows the file, whole
//! samples only) and an event written before its `next_seq` was (`next_seq` follows the events). The audio is kept
//! until the recording is destroyed (an hour is 115 MB), so a server that lost its last commit can always be healed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use es_core::recording::store::{LocalPatch, LocalRecording, LocalRecordingInit, RecordingStore, StoreError, StoredSlideEvent, new_local_recording};
use es_core::types::SlideViewEvent;

const STATE: &str = "state.json";
const AUDIO: &str = "audio.pcm";
const EVENTS: &str = "events.jsonl";

fn io_error(e: io::Error) -> StoreError {
    // ENOSPC (28 on Linux and macOS), ERROR_DISK_FULL (112) / ERROR_HANDLE_DISK_FULL (39) on Windows.
    let full = e.kind() == io::ErrorKind::StorageFull
        || matches!(e.raw_os_error(), Some(28)) && cfg!(unix)
        || matches!(e.raw_os_error(), Some(112 | 39)) && cfg!(windows);
    if full { StoreError::Full } else { StoreError::Io(e.to_string()) }
}

/// A recording id as a folder name: the server's ids are safe already; anything else is refused.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Writes `bytes` to `path` whole: a temporary file, synced, renamed over it.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        // The rename itself survives a power loss once the folder is synced.
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// The spool: the folder holding one folder per live recording.
#[derive(Clone, Debug)]
pub struct Spool {
    root: PathBuf,
}

impl Spool {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Spool { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The recordings with local state, oldest first (a folder without a readable state is skipped).
    pub fn list(&self) -> Vec<LocalRecording> {
        let Ok(entries) = fs::read_dir(&self.root) else { return Vec::new() };
        let mut out: Vec<LocalRecording> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                safe_id(&id).then(|| self.open(&id, 0.)).and_then(|s| s.load().ok().flatten())
            })
            .collect();
        out.sort_by(|a, b| a.created_at.total_cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Makes the local state of a new recording at `now` (ms) unless it exists, and opens it.
    pub fn create(&self, init: &LocalRecordingInit, now: f64) -> Result<SpoolStore, StoreError> {
        if !safe_id(&init.id) {
            return Err(StoreError::Io(format!("not a recording id: {:?}", init.id)));
        }
        let store = self.open(&init.id, now);
        if store.load()?.is_none() {
            fs::create_dir_all(&store.dir).map_err(io_error)?;
            let rec = new_local_recording(init, now);
            // A recording that starts past 0 (acked/captured given) has no audio before that here: the file is
            // offset by nothing, so those bytes read as zeros only if asked for — they never are (the uploader
            // starts at `acked`).
            File::create(store.dir.join(AUDIO)).map_err(io_error)?.set_len(rec.captured).map_err(io_error)?;
            store.write_state(&rec)?;
        }
        Ok(store)
    }

    /// The store of a recording; `now` (ms) stamps its writes.
    pub fn open(&self, id: &str, now: f64) -> SpoolStore {
        SpoolStore { dir: self.root.join(id), id: id.to_string(), now }
    }
}

/// One recording of the spool.
#[derive(Clone, Debug)]
pub struct SpoolStore {
    dir: PathBuf,
    id: String,
    /// The clock of updatedAt (ms).
    pub now: f64,
}

impl SpoolStore {
    fn state_path(&self) -> PathBuf {
        self.dir.join(STATE)
    }

    fn write_state(&self, rec: &LocalRecording) -> Result<(), StoreError> {
        let json = serde_json::to_vec(rec).map_err(|e| StoreError::Io(e.to_string()))?;
        replace(&self.state_path(), &json).map_err(io_error)
    }

    /// The state as written, mended against the audio and the events on disk (see the module's notes).
    fn state(&self) -> Result<LocalRecording, StoreError> {
        self.load()?.ok_or_else(|| StoreError::Missing(self.id.clone()))
    }

    fn audio_len(&self) -> Result<u64, StoreError> {
        match fs::metadata(self.dir.join(AUDIO)) {
            Ok(m) => Ok(m.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(io_error(e)),
        }
    }

    fn events(&self) -> Result<Vec<StoredSlideEvent>, StoreError> {
        let file = match File::open(self.dir.join(EVENTS)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(e)),
        };
        // A line cut short by a crash is not an event.
        Ok(BufReader::new(file).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok()).collect())
    }

    fn write_events(&self, events: &[StoredSlideEvent]) -> Result<(), StoreError> {
        let mut text = String::new();
        for e in events {
            text.push_str(&serde_json::to_string(e).map_err(|e| StoreError::Io(e.to_string()))?);
            text.push('\n');
        }
        replace(&self.dir.join(EVENTS), text.as_bytes()).map_err(io_error)
    }
}

impl RecordingStore for SpoolStore {
    fn id(&self) -> &str {
        &self.id
    }

    fn load(&self) -> Result<Option<LocalRecording>, StoreError> {
        let bytes = match fs::read(self.state_path()) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(e)),
        };
        let mut rec: LocalRecording = serde_json::from_slice(&bytes).map_err(|e| StoreError::Io(e.to_string()))?;
        // Audio synced after the state was: whole samples of it count.
        rec.captured = rec.captured.max(self.audio_len()? & !1);
        if let Some(last) = self.events()?.iter().map(|e| e.seq).max() {
            rec.next_seq = rec.next_seq.max(last + 1);
        }
        Ok(Some(rec))
    }

    fn append_audio(&mut self, bytes: &[u8], at: Option<u64>) -> Result<u64, StoreError> {
        let mut rec = self.state()?;
        if let Some(at) = at {
            if rec.captured >= at + bytes.len() as u64 {
                return Ok(rec.captured);
            }
            if rec.captured != at {
                return Err(StoreError::NotFollowing { at, stored: rec.captured });
            }
        }
        if bytes.is_empty() {
            return Ok(rec.captured);
        }
        let mut f = OpenOptions::new().write(true).create(true).truncate(false).open(self.dir.join(AUDIO)).map_err(io_error)?;
        // Past the last whole sample counted (a torn write of a crash is overwritten).
        f.set_len(rec.captured).map_err(io_error)?;
        f.seek(SeekFrom::Start(rec.captured)).map_err(io_error)?;
        f.write_all(bytes).map_err(io_error)?;
        f.sync_data().map_err(io_error)?;
        rec.captured += bytes.len() as u64;
        rec.updated_at = self.now;
        self.write_state(&rec)?;
        Ok(rec.captured)
    }

    fn read(&self, offset: u64, max: u64) -> Result<Vec<u8>, StoreError> {
        let rec = self.state()?;
        if offset >= rec.captured || max == 0 {
            return Ok(Vec::new());
        }
        let mut f = File::open(self.dir.join(AUDIO)).map_err(io_error)?;
        f.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        let mut out = Vec::new();
        f.take(max.min(rec.captured - offset)).read_to_end(&mut out).map_err(io_error)?;
        Ok(out)
    }

    fn set_acked(&mut self, n: u64) -> Result<(), StoreError> {
        let mut rec = self.state()?;
        if rec.acked != n {
            rec.acked = n;
            self.write_state(&rec)?;
        }
        Ok(())
    }

    fn update(&mut self, patch: &LocalPatch) -> Result<LocalRecording, StoreError> {
        let rec = patch.apply(&self.state()?, self.now);
        self.write_state(&rec)?;
        Ok(rec)
    }

    fn add_event(&mut self, event: SlideViewEvent) -> Result<StoredSlideEvent, StoreError> {
        let mut rec = self.state()?;
        let stored = StoredSlideEvent { seq: rec.next_seq, t: event.t, slide: event.slide };
        let mut f = OpenOptions::new().read(true).append(true).create(true).open(self.dir.join(EVENTS)).map_err(io_error)?;
        let mut line = format!("{}\n", serde_json::to_string(&stored).map_err(|e| StoreError::Io(e.to_string()))?);
        // After a line a crash cut short: on a line of its own.
        let len = f.metadata().map_err(io_error)?.len();
        if len > 0 {
            let mut last = [0u8];
            f.seek(SeekFrom::Start(len - 1)).map_err(io_error)?;
            f.read_exact(&mut last).map_err(io_error)?;
            if last[0] != b'\n' {
                line.insert(0, '\n');
            }
        }
        f.write_all(line.as_bytes()).map_err(io_error)?;
        f.sync_data().map_err(io_error)?;
        rec.next_seq += 1;
        self.write_state(&rec)?;
        Ok(stored)
    }

    fn pending_events(&self, max: usize) -> Result<Vec<StoredSlideEvent>, StoreError> {
        let rec = self.state()?;
        Ok(self.events()?.into_iter().filter(|e| e.seq > rec.events_acked_seq).take(max).collect())
    }

    fn drop_events(&mut self, seq: u64) -> Result<(), StoreError> {
        let mut rec = self.state()?;
        rec.events_acked_seq = rec.events_acked_seq.max(seq);
        let acked = rec.events_acked_seq;
        let left: Vec<StoredSlideEvent> = self.events()?.into_iter().filter(|e| e.seq > acked).collect();
        // The state first: an event the server accepted must not be sent again even if the rewrite fails.
        self.write_state(&rec)?;
        self.write_events(&left)
    }

    fn destroy(&mut self) -> Result<(), StoreError> {
        match fs::remove_dir_all(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_error(e)),
        }
    }
}
