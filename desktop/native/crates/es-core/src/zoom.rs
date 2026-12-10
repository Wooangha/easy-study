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
}
