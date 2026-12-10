//! The local, persistent side of a live recording (web/src/lib/recording/store.ts; DESIGN §22, the protocol spike):
//! the client owns every byte past the server's acknowledged offset, so they must survive a network drop, a restart or
//! a crash. The web client keeps them in IndexedDB (idbStore.ts, not ported); the app keeps them in its own files
//! behind RecordingStore. MemoryRecordingStore has the same semantics (tests, and a fallback that a restart loses).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::pcm::BYTES_PER_SECOND;
use crate::types::SlideViewEvent;

/// Acknowledged audio kept locally (60 s), so a server that lost its last commit can still be healed (409 gap).
pub const KEEP_ACKED_BYTES: u64 = 60 * BYTES_PER_SECOND;

/// What the client remembers about one live recording (LocalRecording).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRecording {
    /// RecordingInfo.id.
    pub id: String,
    pub doc_id: String,
    pub title: String,
    /// Bytes the server has confirmed (fsynced).
    pub acked: u64,
    /// Bytes captured and persisted locally.
    pub captured: u64,
    /// The next slide-view event's sequence number (local only: events are delivered in order).
    pub next_seq: u64,
    /// Events up to this seq were accepted by the server.
    pub events_acked_seq: u64,
    /// The student paused (or the app was restarted: it comes back paused and asks).
    pub want_paused: bool,
    /// What the server was last told (pause / resume).
    pub server_paused: bool,
    /// Stop requested: all audio up to here, then POST stop.
    pub stop_bytes: Option<u64>,
    pub stop_acked: bool,
    pub live_transcribe: bool,
    /// Milliseconds since 1970 when the recording was created.
    pub created_at: f64,
    /// Milliseconds since 1970 of the last local write (audio, pause, stop).
    pub updated_at: f64,
}

/// A new recording's local state (LocalRecordingInit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRecordingInit {
    pub id: String,
    pub doc_id: String,
    pub title: String,
    pub live_transcribe: bool,
    pub acked: Option<u64>,
    pub captured: Option<u64>,
    pub server_paused: Option<bool>,
}

impl LocalRecordingInit {
    pub fn new(id: &str, doc_id: &str, title: &str, live_transcribe: bool) -> Self {
        LocalRecordingInit {
            id: id.into(),
            doc_id: doc_id.into(),
            title: title.into(),
            live_transcribe,
            acked: None,
            captured: None,
            server_paused: None,
        }
    }
}

/// newLocalRecording: nothing captured or sent yet (unless the init says so), at `now` (ms).
pub fn new_local_recording(init: &LocalRecordingInit, now: f64) -> LocalRecording {
    let acked = init.acked.unwrap_or(0);
    LocalRecording {
        id: init.id.clone(),
        doc_id: init.doc_id.clone(),
        title: init.title.clone(),
        acked,
        captured: init.captured.unwrap_or(acked),
        next_seq: 1,
        events_acked_seq: 0,
        want_paused: false,
        server_paused: init.server_paused.unwrap_or(false),
        stop_bytes: None,
        stop_acked: false,
        live_transcribe: init.live_transcribe,
        created_at: now,
        updated_at: now,
    }
}

/// The fields the recorder and the uploader change (RecordingStore.update's patch); None leaves a field as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalPatch {
    pub want_paused: Option<bool>,
    pub server_paused: Option<bool>,
    pub stop_bytes: Option<Option<u64>>,
    pub stop_acked: Option<bool>,
}

impl LocalPatch {
    /// The patched recording, written at `now` (ms).
    pub fn apply(&self, rec: &LocalRecording, now: f64) -> LocalRecording {
        LocalRecording {
            want_paused: self.want_paused.unwrap_or(rec.want_paused),
            server_paused: self.server_paused.unwrap_or(rec.server_paused),
            stop_bytes: self.stop_bytes.unwrap_or(rec.stop_bytes),
            stop_acked: self.stop_acked.unwrap_or(rec.stop_acked),
            updated_at: now,
            ..rec.clone()
        }
    }
}

/// A slide-view event kept until the server accepted it (StoredSlideEvent).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredSlideEvent {
    pub seq: u64,
    pub t: f64,
    pub slide: u32,
}

/// Captured audio at its offset in the recording's byte stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// Bytes from `offset`, at most `max`, out of blocks sorted by offset (readBlocks): it stops at a hole (dropped blocks).
pub fn read_blocks(blocks: &[Block], offset: u64, max: u64) -> Vec<u8> {
    let mut out = Vec::new();
    for b in blocks {
        let got = out.len() as u64;
        if got >= max {
            break;
        }
        let end = b.offset + b.bytes.len() as u64;
        let want = offset + got;
        if end <= want {
            continue;
        }
        if b.offset > want {
            break;
        }
        let from = (want - b.offset) as usize;
        let n = (b.bytes.len() - from).min((max - got) as usize);
        out.extend_from_slice(&b.bytes[from..from + n]);
    }
    out
}

/// A block is still needed once `acked` bytes are confirmed (keepBlock): it ends within the last KEEP_ACKED_BYTES.
pub fn keep_block(block: &Block, acked: u64) -> bool {
    acked < KEEP_ACKED_BYTES || block.offset + block.bytes.len() as u64 > acked - KEEP_ACKED_BYTES
}

/// Why the local store failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The recording has no local state (it was forgotten, or the storage was cleared).
    Missing(String),
    /// Audio at `at` does not follow the `stored` bytes (a hole, or an overlap with other bytes).
    NotFollowing { at: u64, stored: u64 },
    /// The disk is full (the web client's QuotaExceededError).
    Full,
    /// Anything else, with the system's message.
    Io(String),
}

/// One recording's local state, audio blocks and pending slide-view events (RecordingStore). Every method persists
/// before it returns.
pub trait RecordingStore {
    fn id(&self) -> &str;
    fn load(&self) -> Result<Option<LocalRecording>, StoreError>;
    /// Appends captured audio at the current end; the new `captured`. `at`: the offset the bytes belong at — bytes
    /// already stored there (a retried write that had landed) are not stored again, and a store not at `at` refuses
    /// them (no hole, no overlap).
    fn append_audio(&mut self, bytes: &[u8], at: Option<u64>) -> Result<u64, StoreError>;
    /// Persisted bytes from `offset` on, at most `max` (fewer when not captured yet; none when already dropped).
    fn read(&self, offset: u64, max: u64) -> Result<Vec<u8>, StoreError>;
    /// The server acknowledged up to `n`: blocks older than n − KEEP_ACKED_BYTES may be dropped.
    fn set_acked(&mut self, n: u64) -> Result<(), StoreError>;
    fn update(&mut self, patch: &LocalPatch) -> Result<LocalRecording, StoreError>;
    fn add_event(&mut self, event: SlideViewEvent) -> Result<StoredSlideEvent, StoreError>;
    /// Events not yet accepted by the server, oldest first.
    fn pending_events(&self, max: usize) -> Result<Vec<StoredSlideEvent>, StoreError>;
    /// The server accepted the events up to `seq`.
    fn drop_events(&mut self, seq: u64) -> Result<(), StoreError>;
    /// Forget everything about this recording (after the stop was acknowledged, or the recording is gone).
    fn destroy(&mut self) -> Result<(), StoreError>;
}

#[derive(Clone, Debug)]
struct Entry {
    rec: LocalRecording,
    blocks: Vec<Block>,
    events: Vec<StoredSlideEvent>,
}

/// All recordings kept in memory (MemoryRecordingDb): tests, and a fallback a restart loses.
#[derive(Clone, Debug, Default)]
pub struct MemoryRecordingDb {
    entries: BTreeMap<String, Entry>,
}

impl MemoryRecordingDb {
    /// A restart loses what was not uploaded yet.
    pub const PERSISTENT: bool = false;

    /// The recordings with local state.
    pub fn list(&self) -> Vec<LocalRecording> {
        self.entries.values().map(|e| e.rec.clone()).collect()
    }

    /// Makes the local state of a new recording at `now` (ms) unless it exists, and opens it.
    pub fn create(&mut self, init: &LocalRecordingInit, now: f64) -> MemoryRecordingStore<'_> {
        self.entries.entry(init.id.clone()).or_insert_with(|| Entry {
            rec: new_local_recording(init, now),
            blocks: Vec::new(),
            events: Vec::new(),
        });
        self.open(&init.id, now)
    }

    /// The store of a recording; `now` (ms) stamps its writes.
    pub fn open(&mut self, id: &str, now: f64) -> MemoryRecordingStore<'_> {
        MemoryRecordingStore { db: self, id: id.to_string(), now }
    }

    /// The audio blocks kept for a recording (tests).
    pub fn blocks(&self, id: &str) -> &[Block] {
        self.entries.get(id).map_or(&[], |e| &e.blocks)
    }
}

/// One recording of a MemoryRecordingDb.
#[derive(Debug)]
pub struct MemoryRecordingStore<'a> {
    db: &'a mut MemoryRecordingDb,
    id: String,
    /// The clock of updatedAt (ms).
    pub now: f64,
}

impl MemoryRecordingStore<'_> {
    fn entry(&mut self) -> Result<&mut Entry, StoreError> {
        self.db.entries.get_mut(&self.id).ok_or_else(|| StoreError::Missing(self.id.clone()))
    }

    fn entry_ref(&self) -> Result<&Entry, StoreError> {
        self.db.entries.get(&self.id).ok_or_else(|| StoreError::Missing(self.id.clone()))
    }
}

impl RecordingStore for MemoryRecordingStore<'_> {
    fn id(&self) -> &str {
        &self.id
    }

    fn load(&self) -> Result<Option<LocalRecording>, StoreError> {
        Ok(self.db.entries.get(&self.id).map(|e| e.rec.clone()))
    }

    fn append_audio(&mut self, bytes: &[u8], at: Option<u64>) -> Result<u64, StoreError> {
        let now = self.now;
        let e = self.entry()?;
        if let Some(at) = at {
            if e.rec.captured >= at + bytes.len() as u64 {
                return Ok(e.rec.captured);
            }
            if e.rec.captured != at {
                return Err(StoreError::NotFollowing { at, stored: e.rec.captured });
            }
        }
        if bytes.is_empty() {
            return Ok(e.rec.captured);
        }
        e.blocks.push(Block { offset: e.rec.captured, bytes: bytes.to_vec() });
        e.rec.captured += bytes.len() as u64;
        e.rec.updated_at = now;
        Ok(e.rec.captured)
    }

    fn read(&self, offset: u64, max: u64) -> Result<Vec<u8>, StoreError> {
        Ok(read_blocks(&self.entry_ref()?.blocks, offset, max))
    }

    fn set_acked(&mut self, n: u64) -> Result<(), StoreError> {
        let e = self.entry()?;
        e.rec.acked = n;
        e.blocks.retain(|b| keep_block(b, n));
        Ok(())
    }

    fn update(&mut self, patch: &LocalPatch) -> Result<LocalRecording, StoreError> {
        let now = self.now;
        let e = self.entry()?;
        e.rec = patch.apply(&e.rec, now);
        Ok(e.rec.clone())
    }

    fn add_event(&mut self, event: SlideViewEvent) -> Result<StoredSlideEvent, StoreError> {
        let e = self.entry()?;
        let stored = StoredSlideEvent { seq: e.rec.next_seq, t: event.t, slide: event.slide };
        e.events.push(stored);
        e.rec.next_seq += 1;
        Ok(stored)
    }

    fn pending_events(&self, max: usize) -> Result<Vec<StoredSlideEvent>, StoreError> {
        let e = self.entry_ref()?;
        Ok(e.events.iter().filter(|ev| ev.seq > e.rec.events_acked_seq).take(max).copied().collect())
    }

    fn drop_events(&mut self, seq: u64) -> Result<(), StoreError> {
        let e = self.entry()?;
        e.rec.events_acked_seq = e.rec.events_acked_seq.max(seq);
        let acked = e.rec.events_acked_seq;
        e.events.retain(|ev| ev.seq > acked);
        Ok(())
    }

    fn destroy(&mut self) -> Result<(), StoreError> {
        self.db.entries.remove(&self.id);
        Ok(())
    }
}
