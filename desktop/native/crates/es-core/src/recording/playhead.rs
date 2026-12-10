//! The playhead of the recording playing in the 녹음 tab (web/src/lib/recording/playhead.ts; DESIGN §25 "그때 필기
//! 재생"): written by the player (≈ 4 Hz, play / pause, None when the player goes away) and read by the slide viewer,
//! which shows the annotations made up to that moment, and by a memo's "지금 재생 위치 연결". The web client kept it
//! in a module store with listeners; here the cell says whether a write changed it (the app notifies its views then).

/// Where the player of a recording is.
#[derive(Clone, Debug, PartialEq)]
pub struct Playhead {
    pub doc_id: String,
    pub rid: String,
    /// Seconds on the recording clock.
    pub t: f64,
    pub playing: bool,
}

/// The same values (samePlayhead): every field, the time by ===.
pub fn same_playhead(a: Option<&Playhead>, b: Option<&Playhead>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.doc_id == b.doc_id && a.rid == b.rid && a.t == b.t && a.playing == b.playing,
        _ => false,
    }
}

/// The current playhead (getPlayhead / setPlayhead / clearPlayhead).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayheadCell {
    current: Option<Playhead>,
}

impl PlayheadCell {
    pub fn get(&self) -> Option<&Playhead> {
        self.current.as_ref()
    }

    /// Replaces the playhead; false when it held the same values (nothing to notify).
    pub fn set(&mut self, next: Option<Playhead>) -> bool {
        if same_playhead(self.current.as_ref(), next.as_ref()) {
            return false;
        }
        self.current = next;
        true
    }

    /// Clears the playhead if it is the one of `rid` (the player of another recording may have taken over).
    pub fn clear(&mut self, rid: &str) -> bool {
        if self.current.as_ref().is_some_and(|p| p.rid == rid) { self.set(None) } else { false }
    }
}
