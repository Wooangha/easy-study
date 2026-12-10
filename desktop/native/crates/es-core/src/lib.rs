//! What the native app knows without a window or a network: the server's JSON (shared/types.ts) and the pure logic
//! the web client had for it, ported function by function and checked against the TypeScript's own answers
//! (tests/golden, written by scripts/native-golden.ts).

pub mod digest;
pub mod layout;
pub mod markdown;
pub mod organizer;
pub mod picker;
pub mod providers;
pub mod revision;
pub mod types;
pub mod units;
pub mod versions;
pub mod zoom;
