//! Captured audio → the local store, in order (web/src/lib/recording/persister.ts ChunkPersister; DESIGN §22). A chunk
//! the store could not write (a full disk, a lost connection to the database) is not dropped: it stays queued in
//! memory at its offset and is written before the next one, so the store never gets a hole and the recording clock
//! never runs ahead of the audio that will reach the server. The recorder pauses once too much waits in memory
//! (recorder::MAX_UNSAVED_BYTES). The web client chained the writes on a promise; here each call writes the queue.

use std::collections::VecDeque;

use super::store::{RecordingStore, StoreError};

/// What one write of the queue came to (the web client's hooks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Persisted {
    /// Nothing was queued.
    Nothing,
    /// Everything queued is stored: the uploader may send it (onSaved). `recovered`: the store works again after
    /// failures (onRecovered, before onSaved).
    Saved { recovered: bool },
    /// A write failed; the chunk stays queued (onError). `first`: the first failure since the store last worked.
    Failed { error: StoreError, unsaved_bytes: u64, first: bool },
}

/// Writes captured chunks to a store, keeping what it could not write yet (ChunkPersister).
#[derive(Clone, Debug)]
pub struct ChunkPersister {
    queue: VecDeque<(u64, Vec<u8>)>,
    /// The store offset of the next chunk pushed.
    next: u64,
    /// Bytes pushed but not stored yet.
    pub unsaved_bytes: u64,
    /// The last write failed.
    pub failing: bool,
}

impl ChunkPersister {
    /// A persister writing from `start_offset` (the bytes already stored: continuing a recording).
    pub fn new(start_offset: u64) -> Self {
        ChunkPersister { queue: VecDeque::new(), next: start_offset, unsaved_bytes: 0, failing: false }
    }

    /// Queues a chunk and writes the queue.
    pub fn push(&mut self, store: &mut impl RecordingStore, bytes: Vec<u8>) -> Persisted {
        if !bytes.is_empty() {
            let n = bytes.len() as u64;
            self.queue.push_back((self.next, bytes));
            self.next += n;
            self.unsaved_bytes += n;
        }
        self.flush(store)
    }

    /// Writes whatever is queued, oldest first.
    pub fn flush(&mut self, store: &mut impl RecordingStore) -> Persisted {
        if self.queue.is_empty() {
            return Persisted::Nothing;
        }
        while let Some((at, bytes)) = self.queue.front() {
            // With its offset: a retry of a write that did land is not stored twice.
            if let Err(error) = store.append_audio(bytes, Some(*at)) {
                let first = !self.failing;
                self.failing = true;
                return Persisted::Failed { error, unsaved_bytes: self.unsaved_bytes, first };
            }
            self.unsaved_bytes -= bytes.len() as u64;
            self.queue.pop_front();
        }
        let recovered = std::mem::replace(&mut self.failing, false);
        Persisted::Saved { recovered }
    }
}
