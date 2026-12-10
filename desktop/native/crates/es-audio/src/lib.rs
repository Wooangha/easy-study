//! The live recording's audio on this computer (DESIGN §22): what the web client did with IndexedDB and the
//! AudioWorklet. `spool`: the recording's files, which keep every byte the server has not confirmed (they survive a
//! network drop, a restart or a crash); `capture`: the microphone, as 16 kHz mono s16le blocks of 100 ms.

pub mod capture;
pub mod player;
pub mod resample;
pub mod spool;
