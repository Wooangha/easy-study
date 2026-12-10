//! What the native app knows without a window or a network: the server's JSON (shared/types.ts) and the pure logic
//! the web client had for it, ported function by function and checked against the TypeScript's own answers
//! (tests/golden, written by scripts/native-golden.ts).

pub mod annotation_store;
pub mod annotation_text;
pub mod annotations;
pub mod attachments;
pub mod chat;
pub mod composer;
pub mod course_context;
pub mod digest;
pub mod gesture;
pub mod history;
pub mod ink;
pub mod js_date;
pub mod js_number;
pub mod layout;
pub mod llm_choice;
pub mod markdown;
pub mod memo_list;
pub mod menu;
pub mod notes;
pub mod organizer;
pub mod picker;
pub mod providers;
pub mod recording;
pub mod revision;
pub mod text_select;
pub mod types;
pub mod units;
pub mod usage;
pub mod versions;
pub mod zoom;
