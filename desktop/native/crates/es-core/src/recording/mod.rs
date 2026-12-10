//! Lecture recordings, the 녹음 tab and the live recorder (DESIGN §22): the pure logic of web/src/lib/recording/*.ts
//! and of the recording hooks and components, ported module by module. What the web client did with the browser
//! (EventSource, IndexedDB, the AudioWorklet, fetch, timers) is the app's: here the SSE client, the uploader and the
//! store are state machines that say what to do (open a stream, send a request, set a timer) and are told what
//! happened. The texts are the app's (es_i18n, namespace `recording`): here only which one, and the numbers in it.

pub mod events;
pub mod feeds;
pub mod labels;
pub mod markers;
pub mod panel;
pub mod pcm;
pub mod persister;
pub mod playhead;
pub mod rate;
pub mod recorder;
pub mod settings;
pub mod store;
pub mod timeline;
pub mod uploader;
pub mod uploads;

use crate::memo_list::js_space;

/// String.prototype.trim.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}
