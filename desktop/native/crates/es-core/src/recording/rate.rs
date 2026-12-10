//! The playback speed of the 녹음 tab player (web/src/lib/recording/rate.ts and the pure parts of
//! components/recording/PlaybackRate.tsx; DESIGN §22): a 0.5×–3× slider whose dragged thumb follows the pointer and is
//! drawn onto its tick marks, arrow keys in 0.05 steps, a typed rate, the stored value, and where the speech bubble
//! with the slider goes. The texts are es_i18n recording.rate.*.

use serde_json::Value;

use super::js_trim;
use crate::ink::js_round;
use crate::js_number::js_number_string;
use crate::memo_list::js_space;

pub const MIN_RATE: f64 = 0.5;
pub const MAX_RATE: f64 = 3.;
/// The slider's step: arrow keys, and the rate a dragged thumb sets between the tick marks.
pub const RATE_STEP: f64 = 0.05;
/// The slider's tick marks: they draw a dragged thumb onto them; PageUp / PageDown jump between them.
pub const SNAP_RATES: [f64; 9] = [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2., 2.5, 3.];
/// The tick marks with a number under them.
pub const LABELLED_RATES: [f64; 6] = [0.5, 1., 1.5, 2., 2.5, 3.];
/// How far (in ×, on either side) a tick mark holds a dragged thumb on it: about 3.5 px of the bubble's slider.
pub const MAGNET_HOLD: f64 = 0.04;
/// How far (in ×, on either side) a tick mark's pull reaches, about 9 px: between it and MAGNET_HOLD the thumb moves
/// faster than the pointer, so it slides onto the mark and off it again without a jump. Under half the 0.25 between two
/// marks, so the thumb follows the pointer freely in between.
pub const MAGNET_REACH: f64 = 0.1;

/// Math.min / Math.max: NaN wins (f64::min / max drop it).
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

/// Math.sign.
fn js_sign(x: f64) -> f64 {
    if x > 0. {
        1.
    } else if x < 0. {
        -1.
    } else {
        x
    }
}

/// Rates are handled in hundredths so 0.05 steps do not drift (0.1 + 0.2).
fn cents(rate: f64) -> f64 {
    js_round(rate * 100.)
}

fn step_cents() -> f64 {
    cents(RATE_STEP)
}

/// A direction on the slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateDir {
    Up,
    Down,
}

/// A stored rate: any number in range, not only the tick marks (isPlaybackRate).
pub fn is_playback_rate(rate: f64) -> bool {
    (MIN_RATE..=MAX_RATE).contains(&rate)
}

/// The stored rate of a setting's JSON value, if it is one (readStorage with isPlaybackRate).
pub fn read_stored_rate(v: &Value) -> Option<f64> {
    v.as_f64().filter(|&r| is_playback_rate(r))
}

/// Into [MIN_RATE, MAX_RATE] (a typed 9 → 3); NaN stays NaN (clampRate).
pub fn clamp_rate(rate: f64) -> f64 {
    js_min(MAX_RATE, js_max(MIN_RATE, rate))
}

/// A fraction of the slider's travel (0 at its left end … 1 at its right end) → the rate there, not clamped (rateAt).
pub fn rate_at(fraction: f64) -> f64 {
    MIN_RATE + fraction * (MAX_RATE - MIN_RATE)
}

/// Where a dragged thumb is drawn for the pointer's rate `raw` (pullToMark): under the pointer, except near a tick mark,
/// which holds it within MAGNET_HOLD and draws it in from MAGNET_REACH (the thumb catches up with the pointer at the
/// edge of the reach, so the mapping has no jumps). Not rounded: the thumb moves as smoothly as the pointer.
pub fn pull_to_mark(raw: f64) -> f64 {
    if !raw.is_finite() {
        return 1.;
    }
    let r = clamp_rate(raw);
    let mut mark = SNAP_RATES[0];
    for m in SNAP_RATES {
        if (r - m).abs() < (r - mark).abs() {
            mark = m;
        }
    }
    let off = (r - mark).abs();
    if off <= MAGNET_HOLD {
        return mark;
    }
    if off >= MAGNET_REACH {
        return r;
    }
    mark + (js_sign(r - mark) * (off - MAGNET_HOLD) * MAGNET_REACH) / (MAGNET_REACH - MAGNET_HOLD)
}

/// The rate a thumb drawn at `pos` sets: the nearest 0.05 step (a tick mark the thumb is held on is one) (dragRate).
pub fn drag_rate(pos: f64) -> f64 {
    if !pos.is_finite() {
        return 1.;
    }
    (js_round(cents(clamp_rate(pos)) / step_cents()) * step_cents()) / 100.
}

/// One arrow-key step (stepRate): the next 0.05 step in that direction, with no snapping, so the keys never get stuck
/// on a tick mark. A typed rate between steps (1.33) moves to the step next to it (1.35 / 1.3).
pub fn step_rate(rate: f64, dir: RateDir) -> f64 {
    let c = cents(clamp_rate(rate));
    let next = match dir {
        RateDir::Up => ((c / step_cents()).floor() + 1.) * step_cents(),
        RateDir::Down => ((c / step_cents()).ceil() - 1.) * step_cents(),
    };
    clamp_rate(next / 100.)
}

/// PageUp / PageDown: the next tick mark in that direction, the end of the range past the last one (nextSnapRate).
pub fn next_snap_rate(rate: f64, dir: RateDir) -> f64 {
    let c = cents(rate);
    match dir {
        RateDir::Up => SNAP_RATES.into_iter().find(|&m| cents(m) > c).unwrap_or(MAX_RATE),
        RateDir::Down => SNAP_RATES.into_iter().rev().find(|&m| cents(m) < c).unwrap_or(MIN_RATE),
    }
}

/// `\s*(?:×|x|X|배속?)$` removed from the end.
fn strip_suffix(t: &str) -> &str {
    let rest = ["×", "x", "X", "배속", "배"].iter().find_map(|s| t.strip_suffix(s));
    match rest {
        Some(rest) => rest.trim_end_matches(js_space),
        None => t,
    }
}

/// `^(?:\d+(?:\.\d*)?|\.\d+)$`: digits with an optional fraction, or a fraction alone.
fn plain_number(t: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match t.split_once('.') {
        None => !t.is_empty() && digits(t),
        Some((int, frac)) => digits(int) && digits(frac) && !(int.is_empty() && frac.is_empty()),
    }
}

/// A typed rate → the number rounded to 2 decimals, not yet clamped; None when it is not a plain positive number
/// (parseRate). Accepts a trailing ×/x/배 and a decimal comma: "1.25", "1.25×", "1,5", " 2x ", ".75".
pub fn parse_rate(text: &str) -> Option<f64> {
    let t = strip_suffix(js_trim(text)).replacen(',', ".", 1);
    if !plain_number(&t) {
        return None;
    }
    // Rounded in decimal ("1.005" → 1.01), not as 1.005 × 100 = 100.49999…
    let n = js_round(format!("{t}e2").parse::<f64>().ok()?) / 100.;
    n.is_finite().then_some(n)
}

/// "1", "1.5", "1.25", "0.75": the number shown next to "×" (formatRate).
pub fn format_rate(rate: f64) -> String {
    js_number_string(cents(rate) / 100.)
}

/// Where a rate sits on the slider (0 at MIN_RATE … 1 at MAX_RATE): the tick marks and the filled track (rateFraction).
pub fn rate_fraction(rate: f64) -> f64 {
    (clamp_rate(rate) - MIN_RATE) / (MAX_RATE - MIN_RATE)
}

// ---------------------------------------------------------------------------
// The control (PlaybackRate.tsx)
// ---------------------------------------------------------------------------

/// Between the button and the bubble: room for the tail (drawn 8 px out of the bubble).
pub const BUBBLE_GAP: f64 = 10.;
/// The bubble keeps this far from the window's edges.
pub const BUBBLE_MARGIN: f64 = 8.;
/// The tail stays this far from the bubble's ends (its rounded corners).
pub const TAIL_INSET: f64 = 16.;
/// The slider thumb's width: a press this close to its center picks it up where it is.
pub const THUMB_PX: f64 = 16.;
/// How far (px, sideways) a pressed mouse moves before the press becomes a drag; a finger or a pen gets more. A tap
/// wobbles (a trackpad click, a finger): under this it changes nothing.
pub const MOUSE_SLOP: f64 = 3.;
pub const TOUCH_SLOP: f64 = 6.;
/// The typed rate's box takes this many characters.
pub const RATE_BOX_MAX_CHARS: usize = 6;

/// A box on screen (px, window coordinates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Where the speech bubble goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BubblePlacement {
    pub top: f64,
    pub left: f64,
    /// Where the tail points (the button's center), from the bubble's left edge.
    pub tail: f64,
    /// Below the button: there was no room above it.
    pub below: bool,
}

/// The bubble of the speed button (PlaybackRate place()): above the button (the player sits at the bottom of the
/// pane), below it only when there is more room there; centered on it, kept inside the window (`view_w` × `view_h`),
/// the tail pointing at the button. None once the button is off screen: the bubble closes.
pub fn place_bubble(button: ScreenRect, bubble_w: f64, bubble_h: f64, view_w: f64, view_h: f64) -> Option<BubblePlacement> {
    let bottom = button.top + button.height;
    if bottom < 0. || button.top > view_h {
        return None;
    }
    let room_above = button.top - BUBBLE_GAP - BUBBLE_MARGIN;
    let room_below = view_h - bottom - BUBBLE_GAP - BUBBLE_MARGIN;
    let below = room_above < bubble_h && room_below > room_above;
    let top = if below {
        js_min(bottom + BUBBLE_GAP, view_h - BUBBLE_MARGIN - bubble_h)
    } else {
        js_max(BUBBLE_MARGIN, button.top - BUBBLE_GAP - bubble_h)
    };
    let center = button.left + button.width / 2.;
    let left = js_max(BUBBLE_MARGIN, js_min(view_w - BUBBLE_MARGIN - bubble_w, center - bubble_w / 2.));
    let tail = js_max(TAIL_INSET, js_min(bubble_w - TAIL_INSET, center - left));
    Some(BubblePlacement { top, left, tail, below })
}

/// A key on the focused slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateKey {
    /// → or ↑.
    Up,
    /// ← or ↓.
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// The rate after a key on the slider (RateSlider onKeyDown; with Alt, Ctrl or Cmd the key is not the slider's).
pub fn rate_after_key(rate: f64, key: RateKey) -> f64 {
    match key {
        RateKey::Up => step_rate(rate, RateDir::Up),
        RateKey::Down => step_rate(rate, RateDir::Down),
        RateKey::PageUp => next_snap_rate(rate, RateDir::Up),
        RateKey::PageDown => next_snap_rate(rate, RateDir::Down),
        RateKey::Home => MIN_RATE,
        RateKey::End => MAX_RATE,
    }
}

/// What a typed rate does when it is applied (RateBox commit: Enter, the box losing focus, the bubble closing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TypedRate {
    /// An emptied box: the rate stays.
    Empty,
    /// Not a number: the rate stays (recording.rate.notANumber).
    NotANumber,
    /// The rate to set, clamped into the range (`clamped`: recording.rate.clamped, with the ends and the rate set);
    /// `changed`: it differs from the rate now.
    Rate { rate: f64, clamped: bool, changed: bool },
}

pub fn commit_typed_rate(text: &str, rate: f64) -> TypedRate {
    if js_trim(text).is_empty() {
        return TypedRate::Empty;
    }
    let Some(typed) = parse_rate(text) else { return TypedRate::NotANumber };
    let next = clamp_rate(typed);
    TypedRate::Rate { rate: next, clamped: next != typed, changed: next != rate }
}

/// ↑ / ↓ in the typed rate's box: a step from what is typed (or the rate, when that is not a number).
pub fn box_step(text: &str, rate: f64, dir: RateDir) -> f64 {
    step_rate(clamp_rate(parse_rate(text).unwrap_or(rate)), dir)
}

/// The thumb while a pointer holds it (RateSlider's drag): where it is drawn, and whether the press has become a drag
/// yet (until then the thumb glides to the pressed place instead of jumping).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateDrag {
    pub pos: f64,
    pub moving: bool,
}

impl RateDrag {
    /// Held on a tick mark: the thumb swells a little and the mark lights up.
    pub fn caught(&self) -> bool {
        SNAP_RATES.contains(&self.pos)
    }
}

/// The slider's rail on screen: its left edge and width (px).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rail {
    pub left: f64,
    pub width: f64,
}

fn rate_at_x(x: f64, rail: Option<Rail>, rate: f64) -> f64 {
    match rail {
        Some(r) if r.width > 0. => rate_at((x - r.left) / r.width),
        _ => rate,
    }
}

/// The pointer holding the thumb (RateSlider grip): where it was pressed and how far it may wobble there, the rate
/// between it and the thumb's center (picked up off-center), the rate last applied, and once it is a drag, the px the
/// thumb keeps behind it (the slop, so the thumb sets off from where it is instead of jumping).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateGrip {
    x: f64,
    slop: f64,
    offset: f64,
    sent: f64,
    lag: Option<f64>,
}

/// A step of a drag: how the thumb is drawn, and the rate to apply when it changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GripStep {
    pub drag: RateDrag,
    pub set_rate: Option<f64>,
}

impl RateGrip {
    /// A press at `x` on the slider (`mouse`: a mouse, else a finger or a pen) while the rate is `rate`: a press on the
    /// thumb picks it up where it is (a tap on it changes nothing); elsewhere on the track brings it there.
    pub fn press(x: f64, rail: Option<Rail>, rate: f64, mouse: bool) -> (RateGrip, GripStep) {
        let raw = rate_at_x(x, rail, rate);
        let thumb_x = rail.map_or(f64::NAN, |r| r.left + rate_fraction(rate) * r.width);
        let on_thumb = (x - thumb_x).abs() <= THUMB_PX / 2. + 2.;
        let mut grip = RateGrip {
            x,
            slop: if mouse { MOUSE_SLOP } else { TOUCH_SLOP },
            offset: if on_thumb { rate - raw } else { 0. },
            sent: rate,
            lag: None,
        };
        let step = if on_thumb {
            GripStep { drag: RateDrag { pos: rate, moving: false }, set_rate: None }
        } else {
            grip.draw_at(pull_to_mark(raw), false)
        };
        (grip, step)
    }

    /// The pointer moved to `x`; None while it is still a press (within the slop).
    pub fn moved(&mut self, x: f64, rail: Option<Rail>, rate: f64) -> Option<GripStep> {
        let lag = match self.lag {
            Some(lag) => lag,
            None => {
                // Still a press: a typed rate (1.33) under a tapped thumb stays as it is, and a thumb gliding to a pressed
                // place on the track gets there.
                let dx = x - self.x;
                if dx.abs() < self.slop {
                    return None;
                }
                let lag = js_sign(dx) * self.slop;
                self.lag = Some(lag);
                lag
            }
        };
        Some(self.draw_at(pull_to_mark(rate_at_x(x - lag, rail, rate) + self.offset), true))
    }

    fn draw_at(&mut self, pos: f64, moving: bool) -> GripStep {
        let next = drag_rate(pos);
        let set_rate = (next != self.sent).then(|| {
            self.sent = next;
            next
        });
        GripStep { drag: RateDrag { pos, moving }, set_rate }
    }
}
