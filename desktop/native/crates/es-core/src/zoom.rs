//! The slide viewer's zoom (web/src/lib/zoom.ts): a factor of "fit width" (1), from ZOOM_MIN to ZOOM_MAX. The − / ＋
//! buttons step through ZOOM_LEVELS; a pinch or Ctrl+wheel zooms continuously.

/// The steps of the − / ＋ buttons, relative to "fit width" (1).
pub const ZOOM_LEVELS: [f32; 9] = [0.5, 0.67, 0.8, 1., 1.25, 1.5, 2., 3., 4.];
pub const ZOOM_MIN: f32 = ZOOM_LEVELS[0];
pub const ZOOM_MAX: f32 = ZOOM_LEVELS[ZOOM_LEVELS.len() - 1];
/// A zoom this close to 맞춤 (1) is 맞춤.
pub const ZOOM_SNAP: f32 = 0.03;
/// Two zooms closer than this are the same step for the − / ＋ buttons.
const STEP_EPSILON: f32 = 0.01;

/// A zoom inside the range, with three decimals; not a number → 1.
pub fn clamp_zoom(zoom: f32) -> f32 {
    if !zoom.is_finite() {
        return 1.;
    }
    (zoom.clamp(ZOOM_MIN, ZOOM_MAX) * 1000.).round() / 1000.
}

/// clamp_zoom, and 맞춤 when it is within ZOOM_SNAP of it (a continuous zoom).
pub fn snap_zoom(zoom: f32) -> f32 {
    let z = clamp_zoom(zoom);
    if (z - 1.).abs() <= ZOOM_SNAP { 1. } else { z }
}

/// The − (dir -1) / ＋ (dir 1) button: the next level below / above the zoom. At the end of the range, the zoom itself.
pub fn step_zoom(zoom: f32, dir: i32) -> f32 {
    let z = clamp_zoom(zoom);
    if dir > 0 {
        return ZOOM_LEVELS.iter().copied().find(|l| *l > z + STEP_EPSILON).unwrap_or(if z < ZOOM_MAX { ZOOM_MAX } else { z });
    }
    ZOOM_LEVELS.iter().rev().copied().find(|l| *l < z - STEP_EPSILON).unwrap_or(if z > ZOOM_MIN { ZOOM_MIN } else { z })
}

/// '125%'.
pub fn zoom_percent(zoom: f32) -> String {
    format!("{}%", (zoom * 100.).round() as i32)
}

// ---- Ctrl+wheel and the trackpad's pinch ----------------------------------------------------------------------

/// One wheel event counts for at most this many px: a mouse wheel's notch (±100 and more) is one step, not a leap.
const WHEEL_MAX_PX: f32 = 24.;

/// How a wheel event measures its delta (WheelEvent.deltaMode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelUnit {
    Pixels,
    Lines,
    Pages,
}

/// The factor of one Ctrl+wheel event, `delta_y` as the web's (down / fingers together = positive = out): the
/// browser's own pinch uses the same exp(-Δ/100); a wheel's notch is capped to about ×1.27.
pub fn wheel_zoom_factor(delta_y: f32, unit: WheelUnit) -> f32 {
    if !delta_y.is_finite() {
        return 1.;
    }
    let px = match unit {
        WheelUnit::Pixels => delta_y,
        WheelUnit::Lines => delta_y * 16.,
        WheelUnit::Pages => delta_y * 100.,
    };
    (-px.clamp(-WHEEL_MAX_PX, WHEEL_MAX_PX) / 100.).exp()
}

/// The zoom after one Ctrl+wheel event, kept in the range but neither rounded nor snapped to 맞춤: a run of events
/// carries this value on (small trackpad steps would never leave the snap of 맞춤 otherwise) and shows snap_zoom of it.
pub fn wheel_zoom(zoom: f32, delta_y: f32, unit: WheelUnit) -> f32 {
    (zoom * wheel_zoom_factor(delta_y, unit)).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The zoom after one step of a trackpad pinch (macOS gives the change of magnification: 0.1 = 10 % bigger), carried
/// on like wheel_zoom.
pub fn pinch_zoom(zoom: f32, magnification: f32) -> f32 {
    if !magnification.is_finite() {
        return zoom;
    }
    (zoom * (1. + magnification).max(0.1)).clamp(ZOOM_MIN, ZOOM_MAX)
}

// ---- Keeping a point of a slide in place -----------------------------------------------------------------------

/// The native viewer's slides as laid out in its scroller: all the same size, stacked with `gap` above each and
/// below the last, centred across (with `gap` at least on either side once wider than the scroller).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    /// The scroller's size.
    pub view_w: f32,
    pub view_h: f32,
    pub slide_w: f32,
    pub slide_h: f32,
    pub gap: f32,
    pub count: usize,
}

/// A point of a slide: its index and where in it, as fractions of its size (outside it — the gap — below 0 / above 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub index: usize,
    pub x: f32,
    pub y: f32,
}

impl Column {
    fn pitch(&self) -> f32 {
        self.slide_h + self.gap
    }

    fn slide_left(&self) -> f32 {
        let inner = (self.view_w - 2. * self.gap).max(self.slide_w);
        self.gap + (inner - self.slide_w) / 2.
    }

    /// How far it can scroll.
    pub fn max_scroll(&self) -> (f32, f32) {
        let content_w = (self.view_w - 2. * self.gap).max(self.slide_w) + 2. * self.gap;
        let content_h = self.gap + self.count as f32 * self.pitch();
        ((content_w - self.view_w).max(0.), (content_h - self.view_h).max(0.))
    }

    /// The point of a slide under `at` (in the scroller) with the scroller scrolled by `scroll` (≥ 0): the slide it
    /// is on, or the one below the gap it is in; the last past the end.
    pub fn anchor(&self, scroll: (f32, f32), at: (f32, f32)) -> Anchor {
        let (x, y) = (scroll.0 + at.0, scroll.1 + at.1);
        let pitch = self.pitch();
        let index = if pitch > 0. { (y / pitch).floor().max(0.) as usize } else { 0 };
        let index = index.min(self.count.saturating_sub(1));
        let top = self.gap + index as f32 * pitch;
        Anchor {
            index,
            x: if self.slide_w > 0. { (x - self.slide_left()) / self.slide_w } else { 0. },
            y: if self.slide_h > 0. { (y - top) / self.slide_h } else { 0. },
        }
    }

    /// The scroll that puts the anchored point under `at`, inside what the scroller can scroll.
    pub fn scroll_for(&self, anchor: Anchor, at: (f32, f32)) -> (f32, f32) {
        let x = self.slide_left() + anchor.x * self.slide_w - at.0;
        let y = self.gap + anchor.index as f32 * self.pitch() + anchor.y * self.slide_h - at.1;
        let (max_x, max_y) = self.max_scroll();
        (x.clamp(0., max_x), y.clamp(0., max_y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_snaps_and_clamps_like_the_web_viewer() {
        assert_eq!(step_zoom(1., 1), 1.25);
        assert_eq!(step_zoom(1., -1), 0.8);
        assert_eq!(step_zoom(1.249, 1), 1.5);
        assert_eq!(step_zoom(1.3, -1), 1.25);
        assert_eq!(step_zoom(4., 1), 4.);
        assert_eq!(step_zoom(0.5, -1), 0.5);
        assert_eq!(step_zoom(3.9, 1), 4.);
        assert_eq!(snap_zoom(1.02), 1.);
        assert_eq!(snap_zoom(1.04), 1.04);
        assert_eq!(clamp_zoom(9.), 4.);
        assert_eq!(clamp_zoom(f32::NAN), 1.);
        assert_eq!(zoom_percent(1.25), "125%");
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} ≠ {b}");
    }

    #[test]
    fn wheel_like_the_web_viewer() {
        assert!(wheel_zoom_factor(-5., WheelUnit::Pixels) > 1.);
        assert!(wheel_zoom_factor(5., WheelUnit::Pixels) < 1.);
        near(wheel_zoom_factor(-5., WheelUnit::Pixels) * wheel_zoom_factor(5., WheelUnit::Pixels), 1.);
        assert_eq!(wheel_zoom_factor(f32::NAN, WheelUnit::Pixels), 1.);
        // A trackpad's small deltas add up like the browser's own pinch.
        near(wheel_zoom_factor(-2., WheelUnit::Pixels).powi(10), 0.2f32.exp());
        // A mouse wheel's notch is one step, in pixels, lines or pages.
        let notch = wheel_zoom_factor(-100., WheelUnit::Pixels);
        assert!(notch > 1.2 && notch < 1.35);
        assert_eq!(wheel_zoom_factor(-3., WheelUnit::Lines), notch);
        assert_eq!(wheel_zoom_factor(-1., WheelUnit::Pages), notch);
        // The unrounded zoom carries on: small steps leave the snap of 맞춤.
        let mut z = 1.;
        for _ in 0..10 {
            z = wheel_zoom(z, -1., WheelUnit::Pixels);
        }
        assert_eq!(snap_zoom(wheel_zoom(1., -1., WheelUnit::Pixels)), 1.);
        assert!(snap_zoom(z) > 1.);
        assert_eq!(wheel_zoom(4., -100., WheelUnit::Pixels), 4.);
        assert_eq!(wheel_zoom(0.5, 100., WheelUnit::Pixels), 0.5);
        near(pinch_zoom(1., 0.1), 1.1);
        assert_eq!(pinch_zoom(4., 0.5), 4.);
    }

    #[test]
    fn a_point_of_a_slide_stays_under_the_pointer_through_a_zoom() {
        let before = Column { view_w: 1000., view_h: 700., slide_w: 968., slide_h: 544.5, gap: 16., count: 9 };
        let scroll = (0., 900.);
        let at = (300., 350.);
        let anchor = before.anchor(scroll, at);
        assert_eq!(anchor.index, 2, "the pointer is on the third slide");
        // Twice as big: the same point of the same slide is under the pointer again.
        let after = Column { slide_w: 1936., slide_h: 1089., ..before };
        let scrolled = after.scroll_for(anchor, at);
        let again = after.anchor(scrolled, at);
        assert_eq!(again.index, 2);
        near(again.x, anchor.x);
        near(again.y, anchor.y);
        // And back: the scroll it started from.
        let back = before.scroll_for(again, at);
        near(back.0, scroll.0);
        near(back.1, scroll.1);
        // Narrower than the scroller there is nothing to scroll across, and never past either end.
        let small = Column { slide_w: 484., slide_h: 272.25, ..before };
        assert_eq!(small.scroll_for(anchor, at).0, 0.);
        assert_eq!(before.scroll_for(Anchor { index: 0, x: 0., y: -5. }, (0., 0.)), (0., 0.));
        let (_, max_y) = before.max_scroll();
        assert_eq!(before.scroll_for(Anchor { index: 8, x: 0.5, y: 2. }, (0., 0.)).1, max_y);
    }
}
