//! 녹음 tab playback speed (web/tests/recording-rate.test.ts; DESIGN §22): how the tick marks draw a dragged thumb onto
//! them, the rate it sets, arrow-key steps that never get stuck on a mark, the typed rate, and the stored value; plus
//! the control's own decisions (PlaybackRate.tsx: the bubble, the keys, the typed box, the grip).

use std::collections::HashSet;

use es_core::recording::rate::{
    BUBBLE_GAP, BUBBLE_MARGIN, MAGNET_HOLD, MAGNET_REACH, MAX_RATE, MIN_RATE, Rail, RateDir, RateGrip, RateKey, SNAP_RATES, ScreenRect,
    TAIL_INSET, TypedRate, box_step, clamp_rate, commit_typed_rate, drag_rate, format_rate, is_playback_rate, next_snap_rate,
    parse_rate, place_bubble, pull_to_mark, rate_after_key, rate_at, rate_fraction, read_stored_rate, step_rate,
};
use serde_json::json;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// A slow drag across a rail `travel` px long, `step` px at a time: (x, where the thumb is drawn, the rate it sets).
fn sweep(travel: f64, step: f64) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::new();
    let mut x = 0.;
    while x <= travel + 1e-9 {
        let pos = pull_to_mark(rate_at(x / travel));
        out.push((x, pos, drag_rate(pos)));
        x += step;
    }
    out
}

#[test]
fn a_dragged_thumb_is_held_on_a_tick_mark_close_to_it_drawn_in_a_little_further_out_free_in_between() {
    assert_eq!(pull_to_mark(1.5), 1.5);
    assert_eq!(pull_to_mark(1.47), 1.5, "held");
    assert_eq!(pull_to_mark(1.5 + MAGNET_HOLD), 1.5, "held up to MAGNET_HOLD");
    assert_eq!(pull_to_mark(0.88), 0.88, "free past MAGNET_REACH");
    assert!(near(pull_to_mark(0.93), 0.95), "drawn in: 0.07 from 1 → 0.05");
    assert_eq!(pull_to_mark(1.5 + MAGNET_REACH), 1.5 + MAGNET_REACH, "caught up with the pointer at the reach");
    assert!(near(pull_to_mark(1.5 + (MAGNET_HOLD + MAGNET_REACH) / 2.), 1.5 + MAGNET_REACH / 2.), "drawn in: halfway");
    assert!(near(pull_to_mark(1.5 - (MAGNET_HOLD + MAGNET_REACH) / 2.), 1.5 - MAGNET_REACH / 2.), "on either side");
    assert_eq!(pull_to_mark(1.125), 1.125, "halfway between two marks");
    assert_eq!(pull_to_mark(2.25), 2.25);
    assert_eq!(pull_to_mark(0.52), 0.5, "the ends are marks too");
    assert_eq!(pull_to_mark(0.1), 0.5);
    assert_eq!(pull_to_mark(7.), 3.);
    assert_eq!(pull_to_mark(f64::NAN), 1.);
    const { assert!(MAGNET_REACH < 0.125, "the pulls of two marks 0.25 apart do not meet") };
}

#[test]
fn the_rate_follows_the_thumb_in_005_steps_a_held_mark_is_its_own_rate() {
    assert_eq!(drag_rate(1.5), 1.5);
    assert_eq!(drag_rate(1.23), 1.25);
    assert_eq!(drag_rate(1.274), 1.25);
    assert_eq!(drag_rate(1.276), 1.3);
    assert_eq!(drag_rate(1.1249), 1.1);
    assert_eq!(drag_rate(2.2), 2.2);
    assert_eq!(drag_rate(0.5), 0.5);
    assert_eq!(drag_rate(3.2), 3.);
    assert_eq!(drag_rate(f64::NAN), 1.);
    for c in (50..=300).step_by(5) {
        let r = f64::from(c) / 100.;
        assert_eq!(drag_rate(r), r, "{r} stays");
    }
}

#[test]
fn a_place_on_the_rail_is_the_rate_there() {
    assert_eq!(rate_at(0.), MIN_RATE);
    assert_eq!(rate_at(1.), MAX_RATE);
    assert_eq!(rate_at(0.2), 1.);
    for mark in SNAP_RATES {
        assert!(near(rate_at(rate_fraction(mark)), mark));
    }
}

#[test]
fn a_slow_drag_never_jumps_every_mark_catches_it_every_step_is_reachable() {
    for travel in [140., 180., 222., 260., 400.] {
        let px = (MAX_RATE - MIN_RATE) / travel;
        for step in [0.25, 1.] {
            let drag = sweep(travel, step);
            let slope = MAGNET_REACH / (MAGNET_REACH - MAGNET_HOLD);
            for w in drag.windows(2) {
                let moved = w[1].1 - w[0].1;
                assert!(moved >= -1e-9, "{travel}px: the thumb goes one way ({}px)", w[1].0);
                assert!(moved <= slope * step * px + 1e-9, "{travel}px: no jump at {}px ({moved}×)", w[1].0);
            }
            let rates: HashSet<u64> = drag.iter().map(|d| d.2.to_bits()).collect();
            for c in (50..=300).step_by(5) {
                let r = f64::from(c) / 100.;
                assert!(rates.contains(&r.to_bits()), "{r} on a {travel}px rail, {step}px steps");
            }
            for mark in SNAP_RATES {
                let held = drag.iter().filter(|d| d.1 == mark).count() as f64 * step;
                let ends = if mark == MIN_RATE || mark == MAX_RATE { 1. } else { 2. };
                assert!(held >= (ends * MAGNET_HOLD) / px - 2. * step, "{mark} holds the thumb for {held}px of {travel}");
            }
        }
    }
}

#[test]
fn arrow_keys_move_by_005_through_the_marks_from_a_typed_rate_to_the_step_next_to_it() {
    use RateDir::{Down, Up};
    assert_eq!(step_rate(1., Up), 1.05);
    assert_eq!(step_rate(1.05, Down), 1.);
    assert_eq!(step_rate(1., Down), 0.95);
    assert_eq!(step_rate(1.25, Up), 1.3, "leaves a mark");
    assert_eq!(step_rate(1.33, Up), 1.35);
    assert_eq!(step_rate(1.33, Down), 1.3);
    assert_eq!(step_rate(3., Up), 3.);
    assert_eq!(step_rate(0.5, Down), 0.5);
    let mut r = 0.5;
    for _ in 0..50 {
        r = step_rate(r, Up);
    }
    assert_eq!(r, 3., "fifty steps cover the range exactly");
}

#[test]
fn page_up_and_page_down_jump_to_the_next_tick_mark() {
    use RateDir::{Down, Up};
    assert_eq!(next_snap_rate(1., Up), 1.25);
    assert_eq!(next_snap_rate(1.33, Up), 1.5);
    assert_eq!(next_snap_rate(1.33, Down), 1.25);
    assert_eq!(next_snap_rate(2., Up), 2.5);
    assert_eq!(next_snap_rate(3., Up), 3.);
    assert_eq!(next_snap_rate(0.5, Down), 0.5);
    assert_eq!(rate_after_key(1.33, RateKey::PageUp), 1.5);
    assert_eq!(rate_after_key(1.33, RateKey::Down), 1.3);
    assert_eq!(rate_after_key(1.33, RateKey::Home), MIN_RATE);
    assert_eq!(rate_after_key(1.33, RateKey::End), MAX_RATE);
}

#[test]
fn tick_marks_where_they_sit_on_the_track() {
    assert_eq!(SNAP_RATES, [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2., 2.5, 3.]);
    assert_eq!(rate_fraction(0.5), 0.);
    assert_eq!(rate_fraction(1.), 0.2);
    assert_eq!(rate_fraction(3.), 1.);
    assert_eq!(rate_fraction(9.), 1.);
}

#[test]
fn typed_plain_numbers_with_a_suffix_or_a_decimal_comma_more_than_two_decimals_are_rounded() {
    assert_eq!(parse_rate("1.33"), Some(1.33));
    assert_eq!(parse_rate(" 1.25× "), Some(1.25));
    assert_eq!(parse_rate("2x"), Some(2.));
    assert_eq!(parse_rate("1.5 배속"), Some(1.5));
    assert_eq!(parse_rate("1.5배"), Some(1.5));
    assert_eq!(parse_rate("1,5"), Some(1.5));
    assert_eq!(parse_rate(".75"), Some(0.75));
    assert_eq!(parse_rate("2."), Some(2.));
    assert_eq!(parse_rate("1.333"), Some(1.33));
    assert_eq!(parse_rate("1.337"), Some(1.34));
    assert_eq!(parse_rate("1.005"), Some(1.01), "half a hundredth rounds up, not down by float error");
    assert_eq!(parse_rate("1.255"), Some(1.26));
    assert_eq!(parse_rate("0.285"), Some(0.29));
    assert_eq!(parse_rate("2.675"), Some(2.68));
}

#[test]
fn not_a_number_is_none_out_of_range_is_left_to_clamp_rate() {
    for bad in ["", " ", "abc", "-1", "1.2.3", "1e1", "0x2", ".", "1..5", "x", "2xx", "1,5,0"] {
        assert_eq!(parse_rate(bad), None, "{bad}");
    }
    assert_eq!(parse_rate("9"), Some(9.));
    assert_eq!(clamp_rate(9.), 3.);
    assert_eq!(clamp_rate(0.), 0.5);
    assert_eq!(clamp_rate(1.33), 1.33);
    assert!(clamp_rate(f64::NAN).is_nan());
}

#[test]
fn shown_without_trailing_zeros() {
    assert_eq!(format_rate(1.), "1");
    assert_eq!(format_rate(1.5), "1.5");
    assert_eq!(format_rate(1.25), "1.25");
    assert_eq!(format_rate(0.75), "0.75");
    assert_eq!(format_rate(1.1 + 0.2), "1.3");
}

#[test]
fn any_rate_in_range_is_stored_and_restored_not_only_the_tick_marks() {
    assert!(is_playback_rate(1.33));
    assert!(is_playback_rate(0.5));
    assert!(is_playback_rate(3.));
    assert!(is_playback_rate(0.75), "a rate stored by the old menu");
    assert!(!is_playback_rate(3.5));
    assert!(!is_playback_rate(0.25));
    assert!(!is_playback_rate(f64::NAN));
    assert_eq!(read_stored_rate(&json!(1.33)), Some(1.33));
    assert_eq!(read_stored_rate(&json!("1.5")), None);
    assert_eq!(read_stored_rate(&json!(null)), None);
    assert_eq!(read_stored_rate(&json!(3.5)), None);
}

// ---------------------------------------------------------------------------
// PlaybackRate.tsx
// ---------------------------------------------------------------------------

#[test]
fn the_bubble_goes_above_the_button_below_only_when_there_is_more_room_there_inside_the_window() {
    let button = ScreenRect { left: 500., top: 700., width: 40., height: 24. };
    let p = place_bubble(button, 264., 120., 1200., 800.).unwrap();
    assert!(!p.below);
    assert_eq!(p.top, 700. - BUBBLE_GAP - 120.);
    assert_eq!(p.left, 520. - 132.);
    assert_eq!(p.tail, 132.);
    // Near the top: below.
    let p = place_bubble(ScreenRect { top: 40., ..button }, 264., 120., 1200., 800.).unwrap();
    assert!(p.below);
    assert_eq!(p.top, 64. + BUBBLE_GAP);
    // Near the right edge: kept inside, the tail still at the button.
    let p = place_bubble(ScreenRect { left: 1170., ..button }, 264., 120., 1200., 800.).unwrap();
    assert_eq!(p.left, 1200. - BUBBLE_MARGIN - 264.);
    assert_eq!(p.tail, (264. - TAIL_INSET).min(1190. - p.left));
    // Off screen: closed.
    assert_eq!(place_bubble(ScreenRect { top: 900., ..button }, 264., 120., 1200., 800.), None);
    assert_eq!(place_bubble(ScreenRect { top: -30., ..button }, 264., 120., 1200., 800.), None);
}

#[test]
fn a_typed_rate_is_applied_clamped_an_empty_box_or_a_word_keeps_the_rate() {
    assert_eq!(commit_typed_rate("  ", 1.), TypedRate::Empty);
    assert_eq!(commit_typed_rate("fast", 1.), TypedRate::NotANumber);
    assert_eq!(commit_typed_rate("1.33", 1.), TypedRate::Rate { rate: 1.33, clamped: false, changed: true });
    assert_eq!(commit_typed_rate("9x", 1.), TypedRate::Rate { rate: 3., clamped: true, changed: true });
    assert_eq!(commit_typed_rate("1", 1.), TypedRate::Rate { rate: 1., clamped: false, changed: false });
    assert_eq!(box_step("1.33", 1., RateDir::Up), 1.35);
    assert_eq!(box_step("nope", 1., RateDir::Down), 0.95);
    assert_eq!(box_step("9", 1., RateDir::Down), 2.95);
}

#[test]
fn the_grip_a_tap_on_the_thumb_changes_nothing_a_press_on_the_track_brings_it_there_a_drag_sets_off_where_it_is() {
    let rail = Some(Rail { left: 100., width: 250. });
    // The thumb of 1× sits at 100 + 0.2 × 250 = 150.
    let (mut grip, step) = RateGrip::press(151., rail, 1., true);
    assert_eq!(step.set_rate, None);
    assert!(!step.drag.moving);
    assert_eq!(grip.moved(153., rail, 1.), None, "a wobble within the slop");
    let moved = grip.moved(160., rail, 1.).unwrap();
    assert!(moved.drag.moving);
    // 160 − 3 (the slop) − 151 = 6 px past the press: 6 / 250 × 2.5 = 0.06× from where the thumb was.
    assert!(near(moved.drag.pos, pull_to_mark(1. + 0.06)));
    assert_eq!(moved.set_rate, Some(drag_rate(moved.drag.pos)));
    // On the track: the thumb comes to the pressed place (2× at 100 + 0.6 × 250 = 250).
    let (_, step) = RateGrip::press(250., rail, 1., false);
    assert_eq!(step.drag.pos, 2.);
    assert!(step.drag.caught());
    assert_eq!(step.set_rate, Some(2.));
}
