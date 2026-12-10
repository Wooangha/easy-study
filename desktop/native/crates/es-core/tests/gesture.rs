//! What a press on a slide does (es_core::gesture), the cases of web/tests/annotation-gesture.test.ts: hit-testing
//! (the smallest wins, slack for thin bands, ellipses by their shape, text highlights by their line rects, memos
//! never, replay-hidden items never; an unselected rect / ellipse on its outline ring only, in every state), the
//! marquee of 범위 선택 and Shift toggling, the press plan. And those of web/tests/annotation-ink.test.ts that cover
//! this module: 펜 / 지우개 by the kind of pointer, a stroke hit near its centre line, what an eraser move touches, a
//! press or a move that shows a gesture's release went unseen, a pen as a mouse in the other tools.

use std::collections::HashSet;

use es_core::annotations::{Handle, Tool};
use es_core::gesture::*;
use es_core::ink::{InkPoint, NO_PRESSURE, ink_pieces};
use es_core::types::*;

const NOW: &str = "2026-09-29T10:00:00.000Z";

fn r(x: f64, y: f64, w: f64, h: f64) -> RegionRect {
    RegionRect { x, y, w, h }
}

fn p(x: f64, y: f64) -> ImagePoint {
    ImagePoint { x, y }
}

fn item(id: &str, color: AnnotationColor, kind: ItemKind) -> AnnotationItem {
    AnnotationItem { id: id.into(), color, created_at: NOW.into(), updated_at: NOW.into(), recorded_at: None, kind }
}

fn rect(id: &str, x: f64, y: f64, w: f64, h: f64) -> AnnotationItem {
    item(id, AnnotationColor::Yellow, ItemKind::Rect { rect: r(x, y, w, h) })
}

fn ellipse(id: &str, x: f64, y: f64, w: f64, h: f64) -> AnnotationItem {
    item(id, AnnotationColor::Yellow, ItemKind::Ellipse { rect: r(x, y, w, h) })
}

fn band(id: &str, x: f64, y: f64, w: f64, h: f64) -> AnnotationItem {
    item(id, AnnotationColor::Yellow, ItemKind::Highlight { rect: r(x, y, w, h) })
}

fn text_box(id: &str, x: f64, y: f64, w: f64, h: f64) -> AnnotationItem {
    let kind = ItemKind::Text { rect: r(x, y, w, h), text: "hi".into(), size: None, font: None, bold: None, auto_width: None };
    item(id, AnnotationColor::Yellow, kind)
}

fn text_hl(id: &str, rects: &[RegionRect]) -> AnnotationItem {
    let kind = ItemKind::TextHighlight { rects: rects.to_vec(), chars: (0, 10), engine: "pdfium-3".into(), text: "words".into() };
    item(id, AnnotationColor::Yellow, kind)
}

fn memo(id: &str, x: f64, y: f64) -> AnnotationItem {
    let kind = ItemKind::Memo { at: p(x, y), text: String::new(), tags: vec![], collapsed: false, tutor: true, links: vec![], size: None };
    item(id, AnnotationColor::Yellow, kind)
}

/// A 1000 × 600 px slide: 4 px of mouse slack = 0.004 across, 0.0067 down; the outline ring is 5.5 px either side.
fn slop() -> Slop {
    slop_for(1000., 600., false)
}

const NONE: Slop = Slop { x: 0., y: 0., ring: Pad { x: 0., y: 0. }, px: 0., box_w: 1000., box_h: 600. };

fn hit<'a>(items: &'a [AnnotationItem], at: ImagePoint, slop: &Slop, opts: HitOptions) -> Option<&'a str> {
    hit_test_items(items, at, slop, opts).map(|it| it.id.as_str())
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn slop_for_a_few_pixels_per_axis_the_ring_half_the_stroke_wider_more_for_a_finger_nothing_for_a_zero_size_box() {
    let ring = HIT_SLOP_PX + SHAPE_STROKE_PX / 2.;
    let expected =
        Slop { x: HIT_SLOP_PX / 1000., y: HIT_SLOP_PX / 600., ring: Pad { x: ring / 1000., y: ring / 600. }, px: HIT_SLOP_PX, box_w: 1000., box_h: 600. };
    assert_eq!(slop(), expected);
    let touch_ring = TOUCH_HIT_SLOP_PX + SHAPE_STROKE_PX / 2.;
    let touch = Slop {
        x: TOUCH_HIT_SLOP_PX / 1000.,
        y: TOUCH_HIT_SLOP_PX / 600.,
        ring: Pad { x: touch_ring / 1000., y: touch_ring / 600. },
        px: TOUCH_HIT_SLOP_PX,
        box_w: 1000.,
        box_h: 600.,
    };
    assert_eq!(slop_for(1000., 600., true), touch);
    assert_eq!(slop_for(0., 0., false), Slop { x: 0., y: 0., ring: Pad { x: 0., y: 0. }, px: HIT_SLOP_PX, box_w: 0., box_h: 0. });
}

#[test]
fn item_hit_rects_and_bands_by_their_rect_ellipses_by_their_shape_memos_never() {
    let slop = slop();
    let rc = rect("an-r", 0.2, 0.2, 0.3, 0.2);
    assert!(item_hit(&rc, p(0.35, 0.3), &NONE, false));
    assert!(!item_hit(&rc, p(0.51, 0.3), &NONE, false));
    assert!(item_hit(&rc, p(0.503, 0.3), &slop, false)); // 3 px past the edge
    assert!(!item_hit(&rc, p(0.506, 0.3), &slop, false)); // 6 px past
    let e = ellipse("an-e", 0.2, 0.2, 0.4, 0.4);
    assert!(item_hit(&e, p(0.4, 0.4), &NONE, false)); // the centre
    assert!(!item_hit(&e, p(0.21, 0.21), &NONE, false)); // the bounding box's corner is outside the ellipse
    assert!(item_hit(&e, p(0.4, 0.202), &slop, false)); // the top of the arc, within the slack
    assert!(!item_hit(&memo("an-m", 0.5, 0.5), p(0.5, 0.5), &slop, false));
}

#[test]
fn item_hit_outline_a_rect_or_an_ellipse_counts_on_its_ring_only_its_inside_is_empty() {
    let slop = slop();
    let rc = rect("an-r", 0.2, 0.2, 0.3, 0.2);
    assert!(!item_hit(&rc, p(0.35, 0.3), &slop, true)); // the middle of the box
    assert!(item_hit(&rc, p(0.35, 0.3), &slop, false)); // ... which counts without `outline`
    assert!(item_hit(&rc, p(0.2, 0.3), &slop, true)); // on the left edge
    assert!(item_hit(&rc, p(0.204, 0.3), &slop, true)); // 4 px inside the edge
    assert!(item_hit(&rc, p(0.196, 0.3), &slop, true)); // 4 px outside
    assert!(!item_hit(&rc, p(0.207, 0.3), &slop, true)); // 7 px inside: past the ring
    assert!(item_hit(&rc, p(0.35, 0.4), &slop, true)); // the bottom edge (ring.y = 9.2 px of 600)
    assert!(!item_hit(&rc, p(0.35, 0.38), &slop, true)); // 12 px above it
    let e = ellipse("an-e", 0.2, 0.2, 0.4, 0.4);
    assert!(!item_hit(&e, p(0.4, 0.4), &slop, true)); // the centre
    assert!(item_hit(&e, p(0.4, 0.2), &slop, true)); // the top of the arc
    assert!(item_hit(&e, p(0.4, 0.203), &slop, true)); // just inside it
    assert!(!item_hit(&e, p(0.4, 0.23), &slop, true)); // 18 px inside
    // A shape thinner than its ring is all ring.
    assert!(item_hit(&rect("an-thin", 0.2, 0.2, 0.005, 0.005), p(0.2025, 0.2025), &slop, true));
    // Bands, text boxes and text highlights are hit inside whatever the flag says.
    assert!(item_hit(&band("an-b", 0.2, 0.2, 0.3, 0.03), p(0.35, 0.215), &slop, true));
    assert!(item_hit(&text_box("an-x", 0.2, 0.2, 0.3, 0.1), p(0.35, 0.25), &slop, true));
    assert!(item_hit(&text_hl("an-t", &[r(0.1, 0.1, 0.5, 0.03)]), p(0.3, 0.115), &slop, true));
}

#[test]
fn item_hit_a_text_highlight_only_on_one_of_its_line_rects() {
    let t = text_hl("an-t", &[r(0.1, 0.1, 0.5, 0.03), r(0.1, 0.2, 0.3, 0.03)]);
    assert!(item_hit(&t, p(0.3, 0.115), &NONE, false));
    assert!(item_hit(&t, p(0.3, 0.215), &NONE, false));
    assert!(!item_hit(&t, p(0.3, 0.16), &NONE, false));
    assert!(!item_hit(&t, p(0.45, 0.215), &NONE, false)); // past the shorter second line
    assert!((item_area(&t) - (0.5 * 0.03 + 0.3 * 0.03)).abs() < 1e-9);
}

#[test]
fn item_area_a_rect_an_ellipse_a_memo_counts_nothing() {
    assert!((item_area(&rect("a", 0., 0., 0.5, 0.2)) - 0.1).abs() < 1e-9);
    assert!((item_area(&ellipse("b", 0., 0., 0.5, 0.2)) - std::f64::consts::PI / 4. * 0.1).abs() < 1e-9);
    assert_eq!(item_area(&memo("c", 0.1, 0.1)), 0.);
}

#[test]
fn outline_only_an_unselected_shape_is_ring_only_in_every_state_only_a_selected_one_is_not() {
    // The rule is the same whatever the tool: the function takes only the selection.
    let rc = rect("an-r", 0.2, 0.2, 0.3, 0.2);
    assert!(outline_only::<&str>(&[])(&rc));
    assert!(outline_only(&["an-other"])(&rc));
    assert!(!outline_only(&["an-r"])(&rc));
    assert!(!outline_only(&["an-other", "an-r"])(&rc));
}

fn big() -> AnnotationItem {
    rect("an-big", 0.05, 0.05, 0.9, 0.9)
}

fn small() -> AnnotationItem {
    band("an-small", 0.3, 0.4, 0.2, 0.028)
}

#[test]
fn hit_test_items_the_smallest_item_under_the_press_wins_whatever_the_z_order() {
    let (big, small, tiny) = (big(), small(), rect("an-tiny", 0.35, 0.4, 0.05, 0.028));
    let none = HitOptions::default();
    // The big rect drawn last (on top) would take a click on the slide: the band inside it still wins.
    assert_eq!(hit(&[small.clone(), big.clone()], p(0.4, 0.41), &NONE, none), Some("an-small"));
    assert_eq!(hit(&[big.clone(), small.clone()], p(0.4, 0.41), &NONE, none), Some("an-small"));
    assert_eq!(hit(&[big.clone(), small.clone(), tiny], p(0.37, 0.41), &NONE, none), Some("an-tiny"));
    assert_eq!(hit(&[big.clone(), small.clone()], p(0.4, 0.6), &NONE, none), Some("an-big"));
    assert_eq!(hit(&[big, small], p(0.02, 0.02), &NONE, none), None);
    assert_eq!(hit(&[], p(0.5, 0.5), &slop(), none), None);
}

#[test]
fn hit_test_items_equal_areas_the_topmost_later_item_wins() {
    let a = rect("an-a", 0.1, 0.1, 0.2, 0.2);
    let b = rect("an-b", 0.15, 0.15, 0.2, 0.2);
    assert_eq!(hit(&[a.clone(), b.clone()], p(0.2, 0.2), &NONE, HitOptions::default()), Some("an-b"));
    assert_eq!(hit(&[b, a], p(0.2, 0.2), &NONE, HitOptions::default()), Some("an-a"));
}

#[test]
fn hit_test_items_a_thin_band_is_hit_just_outside_its_edge_a_text_box_by_its_rect_memos_are_skipped() {
    let none = HitOptions::default();
    let small = small();
    assert_eq!(hit(std::slice::from_ref(&small), p(0.4, 0.4 - 0.005), &slop(), none), Some("an-small")); // 3 px above (slop.y = 6.7 px)
    assert_eq!(hit(std::slice::from_ref(&small), p(0.4, 0.4 - 0.02), &slop(), none), None); // 12 px above
    let t = text_box("an-text", 0.6, 0.6, 0.18, 0.06);
    assert_eq!(hit(&[t, memo("an-memo", 0.65, 0.62)], p(0.65, 0.62), &NONE, none), Some("an-text"));
    assert_eq!(hit(&[memo("an-memo", 0.65, 0.62)], p(0.65, 0.62), &slop(), none), None);
}

#[test]
fn hit_test_items_items_not_drawn_right_now_are_not_hit() {
    let visible = |it: &AnnotationItem| it.id != "an-small";
    assert_eq!(hit(&[big(), small()], p(0.4, 0.41), &NONE, HitOptions { visible: Some(&visible), ..Default::default() }), Some("an-big"));
}

#[test]
fn hit_test_items_a_box_around_a_paragraph_in_every_state_a_press_inside_the_box_passes_through() {
    let slop = slop();
    let items = [big(), small()];
    let inside = p(0.5, 0.6);
    let selections: [&[&str]; 2] = [&[], &["an-small"]];
    for selected in selections {
        let outline = outline_only(selected);
        let opts = HitOptions { outline: Some(&outline), ..Default::default() };
        assert_eq!(hit(&items, inside, &slop, opts), None);
        assert_eq!(hit(&items, p(0.05, 0.6), &slop, opts), Some("an-big"));
        assert_eq!(hit(&items, p(0.4, 0.41), &slop, opts), Some("an-small"));
    }
    // Selected (alone or in a group), the box is grabbed by its body again.
    assert_eq!(hit(&items, inside, &slop, HitOptions { outline: Some(&outline_only(&["an-big"])), ..Default::default() }), Some("an-big"));
    assert_eq!(hit(&items, inside, &slop, HitOptions { outline: Some(&outline_only(&["an-small", "an-big"])), ..Default::default() }), Some("an-big"));
    // An ellipse the same way: its centre is empty, its arc is the item.
    let ring = [ellipse("an-ring", 0.2, 0.2, 0.4, 0.4)];
    let outline = outline_only::<&str>(&[]);
    let opts = HitOptions { outline: Some(&outline), ..Default::default() };
    assert_eq!(hit(&ring, p(0.4, 0.4), &slop, opts), None);
    assert_eq!(hit(&ring, p(0.4, 0.2), &slop, opts), Some("an-ring"));
}

fn marquee_items() -> [AnnotationItem; 5] {
    [
        big(),
        small(),
        ellipse("an-e", 0.6, 0.6, 0.2, 0.2),
        text_hl("an-t", &[r(0.1, 0.1, 0.5, 0.03), r(0.1, 0.2, 0.3, 0.03)]),
        memo("an-m", 0.8, 0.1),
    ]
}

#[test]
fn marquee_rects_intersect_when_they_overlap_touching_edges_do_not_count() {
    assert!(rects_intersect(&r(0., 0., 0.5, 0.5), &r(0.4, 0.4, 0.2, 0.2)));
    assert!(!rects_intersect(&r(0., 0., 0.5, 0.5), &r(0.5, 0., 0.2, 0.2)));
    assert!(!rects_intersect(&r(0., 0., 0.5, 0.5), &r(0.6, 0.6, 0.2, 0.2)));
}

#[test]
fn marquee_an_item_is_crossed_by_its_rect_a_text_highlight_by_any_line_rect_a_memo_by_the_box_around_its_anchor() {
    let [_, small, e, t, m] = marquee_items();
    assert!(item_intersects(&small, &r(0.45, 0.3, 0.1, 0.2), None));
    assert!(!item_intersects(&small, &r(0.45, 0.5, 0.1, 0.2), None));
    assert!(item_intersects(&e, &r(0.75, 0.75, 0.1, 0.1), None)); // the bounding box counts
    assert!(!item_intersects(&t, &r(0.2, 0.15, 0.05, 0.03), None)); // the gap between the lines
    assert!(item_intersects(&t, &r(0.2, 0.2, 0.05, 0.02), None));
    assert!(item_intersects(&m, &r(0.85, 0.12, 0.05, 0.05), None)); // inside the 12 % × 8 % anchor box
    assert!(!item_intersects(&m, &r(0.5, 0.5, 0.1, 0.1), None));
}

#[test]
fn marquee_select_every_item_the_rectangle_crosses_in_z_order_replay_hidden_items_skipped() {
    let items = marquee_items();
    let none = MarqueeOptions::default();
    assert_eq!(marquee_select(&items, &r(0.25, 0.35, 0.5, 0.4), none), ids(&["an-big", "an-small", "an-e"]));
    let visible = |it: &AnnotationItem| it.id != "an-small";
    let opts = MarqueeOptions { visible: Some(&visible), ..Default::default() };
    assert_eq!(marquee_select(&items, &r(0.25, 0.35, 0.5, 0.4), opts), ids(&["an-big", "an-e"]));
    assert_eq!(marquee_select(&items[1..3], &r(0., 0., 0.01, 0.01), none), ids(&[]));
    // A rectangle drawn over the whole slide takes everything, the memo included.
    assert_eq!(marquee_select(&items, &r(0., 0., 1., 1.), none), ids(&["an-big", "an-small", "an-e", "an-t", "an-m"]));
}

#[test]
fn marquee_a_memo_is_crossed_by_its_card_as_drawn_when_measured_else_by_the_anchor_box() {
    // A memo anchored at (0.8, 0.9): its 24 % × ~30 % card is drawn clamped to the slide's bottom-right corner.
    let corner = memo("an-c", 0.8, 0.9);
    let card = r(0.76, 0.7, 0.24, 0.3);
    let lower_half = r(0.78, 0.88, 0.1, 0.1);
    assert!(item_intersects(&corner, &lower_half, Some(card)));
    assert!(item_intersects(&corner, &lower_half, None), "the anchor box happens to be there too");
    let upper_half = r(0.78, 0.72, 0.1, 0.05); // over the drawn card, above the anchor box (0.8–0.92 × 0.9–0.98 clamped)
    assert!(item_intersects(&corner, &upper_half, Some(card)));
    assert!(!item_intersects(&corner, &upper_half, None));
    let measured = |it: &AnnotationItem| (it.id == "an-c").then_some(card);
    let items = [big(), corner.clone()];
    assert_eq!(marquee_select(&items, &upper_half, MarqueeOptions { box_of: Some(&measured), ..Default::default() }), ids(&["an-big", "an-c"]));
    assert_eq!(marquee_select(&items, &upper_half, MarqueeOptions::default()), ids(&["an-big"]));
    // A measurement that is missing falls back to the anchor box.
    let missing = |_: &AnnotationItem| None;
    let opts = MarqueeOptions { box_of: Some(&missing), ..Default::default() };
    assert_eq!(marquee_select(&[small(), corner], &r(0.85, 0.92, 0.05, 0.05), opts), ids(&["an-c"]));
    // A text highlight / shape is still hit by its own geometry: a box given is used as given (box_of is for memos).
    let tiny = |_: &AnnotationItem| Some(r(0., 0., 0.01, 0.01));
    assert_eq!(marquee_select(&[small()], &r(0.45, 0.3, 0.1, 0.2), MarqueeOptions { box_of: Some(&tiny), ..Default::default() }), ids(&[]));
}

#[test]
fn shift_click_toggles_one_id_shift_drag_adds_without_duplicates_keeping_the_order_first_seen() {
    assert_eq!(toggle_id(&[], "a"), ids(&["a"]));
    assert_eq!(toggle_id(&ids(&["a", "b"]), "a"), ids(&["b"]));
    assert_eq!(toggle_id(&ids(&["a"]), "b"), ids(&["a", "b"]));
    assert_eq!(union_ids(&ids(&["a", "b"]), &ids(&["b", "c"])), ids(&["a", "b", "c"]));
    assert_eq!(union_ids(&[], &ids(&["x"])), ids(&["x"]));
}

// ---------------------------------------------------------------------------
// pressPlan
// ---------------------------------------------------------------------------

fn press<'a>(tool: Tool, item: Option<&'a AnnotationItem>, selected: bool, touch: bool) -> PressInput<'a> {
    PressInput { tool, item, selected, touch, ..Default::default() }
}

fn plan_r() -> AnnotationItem {
    rect("an-r", 0.2, 0.2, 0.3, 0.2)
}

fn plan_t() -> AnnotationItem {
    text_hl("an-t", &[r(0.1, 0.1, 0.5, 0.03)])
}

#[test]
fn press_plan_the_default_state_empty_area_is_the_region_gesture_an_item_is_selected_and_moved() {
    let rc = plan_r();
    assert_eq!(press_plan(&press(Tool::Select, None, false, false)), PressPlan::Region);
    assert_eq!(press_plan(&PressInput { shift: true, ..press(Tool::Select, None, false, false) }), PressPlan::Region);
    assert_eq!(press_plan(&press(Tool::Select, Some(&rc), false, false)), PressPlan::Select { item: &rc, moves: true });
    // Part of a selection already: selected again (the viewer then moves the whole group from here).
    assert_eq!(press_plan(&press(Tool::Select, Some(&rc), true, false)), PressPlan::Select { item: &rc, moves: true });
}

#[test]
fn press_plan_marquee_empty_area_drags_a_marquee_an_item_is_selected_like_with_any_tool() {
    let rc = plan_r();
    assert_eq!(press_plan(&press(Tool::Marquee, None, false, false)), PressPlan::Marquee { add: false, immediate: false });
    assert_eq!(press_plan(&PressInput { shift: true, ..press(Tool::Marquee, None, false, false) }), PressPlan::Marquee { add: true, immediate: false });
    assert_eq!(press_plan(&press(Tool::Marquee, None, false, true)), PressPlan::Marquee { add: false, immediate: true });
    assert_eq!(press_plan(&press(Tool::Marquee, Some(&rc), false, false)), PressPlan::Select { item: &rc, moves: true });
}

#[test]
fn press_plan_shift_click_on_an_item_toggles_it_in_every_state_and_never_moves_it() {
    let (rc, t) = (plan_r(), plan_t());
    for tool in [Tool::Select, Tool::Marquee, Tool::Highlight, Tool::TextHighlight, Tool::Rect, Tool::Memo] {
        assert_eq!(press_plan(&PressInput { shift: true, ..press(tool, Some(&rc), false, false) }), PressPlan::Toggle { item: &rc });
        assert_eq!(press_plan(&PressInput { shift: true, ..press(tool, Some(&rc), true, false) }), PressPlan::Toggle { item: &rc });
    }
    // A text highlight too (Shift beats the re-drag of 텍스트 형광), and on touch.
    assert_eq!(press_plan(&PressInput { shift: true, ..press(Tool::TextHighlight, Some(&t), false, false) }), PressPlan::Toggle { item: &t });
    assert_eq!(press_plan(&PressInput { shift: true, ..press(Tool::Rect, Some(&rc), false, true) }), PressPlan::Toggle { item: &rc });
    // Shift on empty area with a drawing tool still draws.
    assert_eq!(press_plan(&PressInput { shift: true, ..press(Tool::Rect, None, false, false) }), PressPlan::Draw { tool: Tool::Rect, immediate: false });
}

#[test]
fn press_plan_with_any_drawing_tool_an_item_under_the_press_is_selected_never_drawn_over() {
    let rc = plan_r();
    for tool in [Tool::Highlight, Tool::TextHighlight, Tool::Rect, Tool::Ellipse, Tool::Text, Tool::Memo] {
        assert_eq!(press_plan(&press(tool, Some(&rc), false, false)), PressPlan::Select { item: &rc, moves: true });
        assert_eq!(press_plan(&press(tool, Some(&rc), true, false)), PressPlan::Select { item: &rc, moves: true });
    }
}

#[test]
fn press_plan_empty_area_with_a_tool_draws_click_tools_and_touch_are_live_at_once() {
    assert_eq!(press_plan(&press(Tool::Rect, None, false, false)), PressPlan::Draw { tool: Tool::Rect, immediate: false });
    assert_eq!(press_plan(&press(Tool::Highlight, None, false, false)), PressPlan::Draw { tool: Tool::Highlight, immediate: false });
    assert_eq!(press_plan(&press(Tool::Text, None, false, false)), PressPlan::Draw { tool: Tool::Text, immediate: true });
    assert_eq!(press_plan(&press(Tool::Memo, None, false, false)), PressPlan::Draw { tool: Tool::Memo, immediate: true });
    assert_eq!(press_plan(&press(Tool::Ellipse, None, false, true)), PressPlan::Draw { tool: Tool::Ellipse, immediate: true });
}

#[test]
fn press_plan_a_text_highlight_is_selected_but_never_moved_under_its_own_tool_it_is_re_dragged() {
    let (rc, t) = (plan_r(), plan_t());
    assert_eq!(press_plan(&press(Tool::Select, Some(&t), false, false)), PressPlan::Select { item: &t, moves: false });
    assert_eq!(press_plan(&press(Tool::Highlight, Some(&t), true, false)), PressPlan::Select { item: &t, moves: false });
    assert_eq!(press_plan(&press(Tool::TextHighlight, Some(&t), false, false)), PressPlan::Redraw { item: &t, immediate: false });
    assert_eq!(press_plan(&press(Tool::TextHighlight, Some(&t), true, true)), PressPlan::Redraw { item: &t, immediate: true });
    // Only a text highlight: 텍스트 형광 on a band or a box selects it like any tool.
    assert_eq!(press_plan(&press(Tool::TextHighlight, Some(&rc), false, false)), PressPlan::Select { item: &rc, moves: true });
}

#[test]
fn press_plan_on_touch_an_unselected_item_is_only_selected_first() {
    let rc = plan_r();
    assert_eq!(press_plan(&press(Tool::Rect, Some(&rc), false, true)), PressPlan::Select { item: &rc, moves: false });
    assert_eq!(press_plan(&press(Tool::Rect, Some(&rc), true, true)), PressPlan::Select { item: &rc, moves: true });
}

#[test]
fn press_plan_handles_resize_their_item_markers_are_left_to_their_own_button() {
    let (rc, t, m) = (plan_r(), plan_t(), memo("an-m", 0.5, 0.5));
    let handle = |h| PressTarget::Handle(h);
    assert_eq!(
        press_plan(&PressInput { target: handle(Handle::Se), ..press(Tool::Memo, Some(&rc), true, false) }),
        PressPlan::Resize { item: &rc, handle: Handle::Se }
    );
    assert_eq!(press_plan(&PressInput { target: handle(Handle::E), ..press(Tool::Select, Some(&t), true, false) }), PressPlan::Ignore);
    assert_eq!(press_plan(&PressInput { target: handle(Handle::E), ..press(Tool::Select, Some(&m), true, false) }), PressPlan::Ignore);
    assert_eq!(press_plan(&PressInput { target: handle(Handle::E), ..press(Tool::Select, None, false, false) }), PressPlan::Ignore);
    assert_eq!(press_plan(&PressInput { target: PressTarget::Marker, ..press(Tool::Rect, Some(&rc), false, false) }), PressPlan::Ignore);
    assert!(can_resize(&rc));
    assert!(!can_resize(&t));
    assert!(!can_resize(&m));
}

// ---------------------------------------------------------------------------
// 펜 / 지우개 (web/tests/annotation-ink.test.ts)
// ---------------------------------------------------------------------------

/// A 16:9 slide image rendered 1600 × 900 px.
const ASPECT: f64 = 16. / 9.;
const SIZE: (f64, f64) = (1600., 900.);
const WIDTH: f64 = INK_WIDTHS[1];

/// A stroke through `points` (image coordinates, no pressure), as the viewer stores it.
fn stroke(id: &str, points: &[(f64, f64)]) -> AnnotationItem {
    let pts: Vec<InkPoint> = points.iter().map(|&(x, y)| InkPoint { x, y, p: NO_PRESSURE }).collect();
    let (rect, pts) = ink_pieces(&pts, WIDTH, ASPECT).remove(0);
    item(id, AnnotationColor::Black, ItemKind::Ink { rect, width: WIDTH, pts })
}

/// A horizontal line across the middle.
fn line() -> AnnotationItem {
    stroke("an-00000000000a", &[(0.2, 0.5), (0.6, 0.5)])
}

fn diagonal() -> AnnotationItem {
    stroke("an-00000000000b", &[(0.2, 0.2), (0.6, 0.6)])
}

/// The plan's kind, as the web test compares it.
fn kind(plan: PressPlan) -> &'static str {
    match plan {
        PressPlan::Ignore => "ignore",
        PressPlan::Resize { .. } => "resize",
        PressPlan::Select { .. } => "select",
        PressPlan::Toggle { .. } => "toggle",
        PressPlan::Draw { .. } => "draw",
        PressPlan::Marquee { .. } => "marquee",
        PressPlan::Redraw { .. } => "redraw",
        PressPlan::Region => "region",
        PressPlan::Ink => "ink",
        PressPlan::Erase => "erase",
    }
}

/// A press under 펜 by `pointer`, with `touch` as the web viewer sets it for that pointer.
fn pen<'a>(pointer: PointerKind) -> PressInput<'a> {
    PressInput { tool: Tool::Pen, pointer: Some(pointer), touch: pointer != PointerKind::Mouse, ..Default::default() }
}

#[test]
fn under_pen_a_pen_or_the_mouse_writes_over_items_too_a_finger_does_nothing_unless_finger_ink() {
    use PointerKind::*;
    let (line, under) = (line(), band("an-00000000000c", 0., 0., 1., 1.));
    assert_eq!(kind(press_plan(&pen(Pen))), "ink");
    assert_eq!(kind(press_plan(&pen(Mouse))), "ink");
    assert_eq!(kind(press_plan(&PressInput { item: Some(&line), ..pen(Pen) })), "ink", "no select / move under the pen");
    assert_eq!(kind(press_plan(&PressInput { item: Some(&under), selected: true, shift: true, ..pen(Mouse) })), "ink");
    assert_eq!(kind(press_plan(&pen(Touch))), "ignore");
    assert_eq!(kind(press_plan(&PressInput { item: Some(&line), ..pen(Touch) })), "ignore");
    assert_eq!(kind(press_plan(&PressInput { finger_ink: true, ..pen(Touch) })), "ink");
    // Without a pointer kind: touch → a finger.
    assert_eq!(kind(press_plan(&PressInput { tool: Tool::Pen, touch: true, ..Default::default() })), "ignore");
}

#[test]
fn under_pen_a_pens_eraser_end_or_barrel_button_erases_the_mouses_buttons_do_not() {
    assert_eq!(kind(press_plan(&PressInput { buttons: 32, ..pen(PointerKind::Pen) })), "erase");
    assert_eq!(kind(press_plan(&PressInput { buttons: 2, ..pen(PointerKind::Pen) })), "erase");
    assert_eq!(kind(press_plan(&PressInput { buttons: 1, ..pen(PointerKind::Pen) })), "ink");
    assert_eq!(kind(press_plan(&PressInput { buttons: 2, ..pen(PointerKind::Mouse) })), "ink");
}

#[test]
fn eraser_a_pen_or_the_mouse_erases_a_finger_only_with_finger_ink() {
    let line = line();
    let eraser = |pointer| PressInput { tool: Tool::Eraser, ..pen(pointer) };
    assert_eq!(kind(press_plan(&eraser(PointerKind::Pen))), "erase");
    assert_eq!(kind(press_plan(&PressInput { item: Some(&line), ..eraser(PointerKind::Mouse) })), "erase");
    assert_eq!(kind(press_plan(&eraser(PointerKind::Touch))), "ignore");
    assert_eq!(kind(press_plan(&PressInput { finger_ink: true, ..eraser(PointerKind::Touch) })), "erase");
}

#[test]
fn under_pen_handles_and_markers_keep_their_meaning_the_other_tools_do_not_care_about_the_pen() {
    let line = line();
    let stylus = pen(PointerKind::Pen);
    assert_eq!(kind(press_plan(&PressInput { target: PressTarget::Handle(Handle::Se), item: Some(&line), ..stylus })), "resize");
    assert_eq!(kind(press_plan(&PressInput { target: PressTarget::Marker, ..stylus })), "ignore");
    assert_eq!(kind(press_plan(&PressInput { tool: Tool::Rect, item: Some(&line), ..stylus })), "select");
    assert_eq!(kind(press_plan(&PressInput { tool: Tool::Select, buttons: 32, ..stylus })), "region");
}

#[test]
fn a_stroke_is_hit_near_its_centre_line_slack_plus_half_width_never_in_the_rest_of_its_box() {
    // 4 px; the stroke's widest half width is 0.0032 × 900 × 1.3 / 2 ≈ 1.9 px.
    let slop = slop_for(SIZE.0, SIZE.1, false);
    let (line, diagonal) = (line(), diagonal());
    assert!(item_hit(&line, p(0.4, 0.5), &slop, false));
    assert!(item_hit(&line, p(0.4, 0.5 + 5. / 900.), &slop, false));
    assert!(!item_hit(&line, p(0.4, 0.5 + 10. / 900.), &slop, false));
    assert!(item_hit(&diagonal, p(0.4, 0.4), &slop, false));
    assert!(!item_hit(&diagonal, p(0.55, 0.25), &slop, false), "inside its bounding box, far from the line");
    assert!(!item_hit(&diagonal, p(0.55, 0.25), &slop, true), "selected or not");
}

#[test]
fn a_stroke_beats_the_band_under_it_off_the_line_the_band_is_hit() {
    let slop = slop_for(SIZE.0, SIZE.1, false);
    let (line, under) = (line(), band("an-00000000000c", 0.1, 0.45, 0.6, 0.1));
    assert_eq!(item_area(&line), 0.);
    let none = HitOptions::default();
    assert_eq!(hit(&[line.clone(), under.clone()], p(0.4, 0.5), &slop, none), Some(line.id.as_str()));
    assert_eq!(hit(&[under.clone(), line.clone()], p(0.4, 0.5), &slop, none), Some(line.id.as_str()));
    assert_eq!(hit(&[line, under.clone()], p(0.4, 0.53), &slop, none), Some(under.id.as_str()));
}

#[test]
fn the_marquee_takes_a_stroke_by_its_box() {
    let strokes = [line(), diagonal()];
    let none = MarqueeOptions::default();
    // Far from the diagonal's line but inside its box: taken.
    assert_eq!(marquee_select(&strokes, &r(0.5, 0.22, 0.05, 0.05), none), ids(&["an-00000000000b"]));
    assert_eq!(marquee_select(&strokes, &r(0.5, 0.49, 0.05, 0.02), none), ids(&["an-00000000000a", "an-00000000000b"]));
    assert_eq!(marquee_select(&strokes, &r(0.7, 0.7, 0.05, 0.05), none), ids(&[]));
}

fn erase(items: &[AnnotationItem], a: ImagePoint, b: ImagePoint, opts: EraseOptions) -> Vec<String> {
    eraser_hits(items, a, b, SIZE.0, SIZE.1, opts)
}

#[test]
fn eraser_a_move_across_a_stroke_erases_it_only_strokes_are_erased() {
    let (line, diagonal, under) = (line(), diagonal(), band("an-00000000000c", 0.1, 0.45, 0.6, 0.1));
    let d = EraseOptions::default();
    assert_eq!(erase(&[line.clone(), under.clone(), diagonal.clone()], p(0.3, 0.45), p(0.3, 0.55), d), ids(&[&line.id]));
    assert_eq!(erase(&[line.clone(), diagonal.clone()], p(0.25, 0.1), p(0.45, 0.6), d), ids(&[&line.id, &diagonal.id]));
    assert_eq!(erase(&[line, under], p(0.3, 0.4), p(0.35, 0.45), d), ids(&[]));
    // A slide not laid out yet erases nothing.
    assert_eq!(eraser_hits(&[diagonal], p(0.4, 0.4), p(0.4, 0.4), 0., 900., d), ids(&[]));
}

#[test]
fn eraser_a_tap_within_the_eraser_radius_8_px_plus_the_half_width() {
    let line = [line()];
    let (near, far) = (p(0.4, 0.5 + 9. / 900.), p(0.4, 0.5 + 14. / 900.));
    assert_eq!(erase(&line, near, near, EraseOptions::default()), ids(&["an-00000000000a"]));
    assert_eq!(erase(&line, far, far, EraseOptions::default()), ids(&[]));
}

#[test]
fn eraser_strokes_erased_already_and_strokes_not_drawn_now_are_left_out() {
    let line = [line()];
    let (a, b) = (p(0.3, 0.45), p(0.3, 0.55));
    let erased: HashSet<String> = HashSet::from([line[0].id.clone()]);
    assert_eq!(erase(&line, a, b, EraseOptions { skip: Some(&erased), ..Default::default() }), ids(&[]));
    let hidden = |_: &AnnotationItem| false;
    assert_eq!(erase(&line, a, b, EraseOptions { visible: Some(&hidden), ..Default::default() }), ids(&[]));
}

#[test]
fn a_marquee_over_thousands_of_strokes_the_selection_union_keeps_the_order_without_duplicates() {
    let all: Vec<String> = (0..3000).map(|i| format!("an-{i:012}")).collect();
    assert_eq!(union_ids(&all[..1500], &all), all);
    assert_eq!(union_ids(&ids(&["b", "a"]), &ids(&["a", "c", "c"])), ids(&["b", "a", "c"]));
}

// ---------------------------------------------------------------------------
// The pointer of a gesture (web/tests/annotation-ink.test.ts)
// ---------------------------------------------------------------------------

fn down(kind: PointerKind, pointer_id: i32, primary: bool, button: i16) -> PointerPress {
    PointerPress { pointer_id, kind, primary, button }
}

#[test]
fn accepts_press_a_pen_that_is_not_the_primary_pointer_still_writes_a_second_finger_or_a_mouses_other_button_does_not() {
    use PointerKind::*;
    assert!(accepts_press(&down(Pen, 2, false, 0)));
    assert!(accepts_press(&down(Pen, 2, true, 0)));
    assert!(!accepts_press(&down(Touch, 3, false, 0)));
    assert!(accepts_press(&down(Touch, 3, true, 0)));
    assert!(accepts_press(&down(Mouse, 1, true, 0)));
    assert!(!accepts_press(&down(Mouse, 1, true, 2)));
}

fn held(kind: PointerKind, pointer_id: i32, stroke: bool, active: bool) -> HeldGesture {
    HeldGesture { pointer_id, kind, stroke, active, down_at: None }
}

/// The pen's stroke of the web test (pointer 5, live).
fn pen_stroke() -> HeldGesture {
    held(PointerKind::Pen, 5, true, true)
}

fn over(current: Option<HeldGesture>, kind: PointerKind, pointer_id: i32, primary: bool) -> PressOver {
    press_over(current.as_ref(), &down(kind, pointer_id, primary, 0))
}

#[test]
fn press_over_no_gesture_registered_the_press_starts_one() {
    assert_eq!(over(None, PointerKind::Pen, 7, true), PressOver::Start);
}

#[test]
fn press_over_a_new_press_of_the_pen_or_the_mouse_finishes_a_stroke_still_registered() {
    use PointerKind::*;
    // A pen may give every contact a new pointer id: the old stroke's release was lost.
    assert_eq!(over(Some(pen_stroke()), Pen, 6, false), PressOver::Finish);
    assert_eq!(over(Some(held(Mouse, 1, true, true)), Mouse, 1, true), PressOver::Finish, "the mouse is always pointer 1");
    assert_eq!(over(Some(held(Mouse, 1, true, true)), Pen, 9, true), PressOver::Finish);
    assert_eq!(over(Some(pen_stroke()), Mouse, 1, true), PressOver::Finish);
    // The gesture's own pointer pressed again: it cannot have been down.
    assert_eq!(over(Some(pen_stroke()), Pen, 5, true), PressOver::Finish);
    assert_eq!(over(Some(held(Touch, 3, true, true)), Touch, 3, true), PressOver::Finish);
}

#[test]
fn press_over_any_other_gesture_left_behind_is_dropped_by_the_next_press_of_the_pen_or_the_mouse() {
    use PointerKind::*;
    assert_eq!(over(Some(held(Pen, 5, false, true)), Pen, 6, true), PressOver::Drop, "a move whose release was lost does not make the slides ignore the pen");
    assert_eq!(over(Some(held(Pen, 5, false, false)), Pen, 6, true), PressOver::Drop);
    assert_eq!(over(Some(held(Mouse, 1, false, true)), Mouse, 1, true), PressOver::Drop);
}

#[test]
fn press_over_a_pen_replaces_what_a_finger_or_a_palm_started_a_stroke_under_finger_ink_too() {
    use PointerKind::*;
    assert_eq!(over(Some(held(Touch, 3, true, true)), Pen, 6, true), PressOver::Drop, "the palm wrote it");
    assert_eq!(over(Some(held(Touch, 3, false, false)), Pen, 6, true), PressOver::Drop);
}

#[test]
fn press_over_a_palm_or_a_second_finger_during_a_gesture_is_not_a_press() {
    use PointerKind::*;
    assert_eq!(over(Some(pen_stroke()), Touch, 3, true), PressOver::Ignore, "a palm landing during a stroke of the pen");
    assert_eq!(over(Some(pen_stroke()), Touch, 3, false), PressOver::Ignore);
    assert_eq!(over(Some(held(Mouse, 1, false, true)), Touch, 3, true), PressOver::Ignore);
    // Not live yet: a palm does not cancel the pen's pending drag.
    assert_eq!(over(Some(held(Pen, 5, false, false)), Touch, 3, true), PressOver::Ignore);
    // Only the first finger of a new sequence replaces a finger's gesture.
    let finger = held(Touch, 3, false, true);
    assert_eq!(over(Some(finger), Touch, 4, false), PressOver::Ignore, "a second finger during a live drag");
    assert_eq!(over(Some(HeldGesture { active: false, ..finger }), Touch, 4, false), PressOver::Cancel, "two fingers pinch");
    assert_eq!(over(Some(finger), Touch, 8, true), PressOver::Drop, "a new first finger: the old one is gone");
    assert_eq!(over(Some(held(Touch, 3, true, true)), Touch, 8, true), PressOver::Finish);
}

fn moved(kind: PointerKind, pointer_id: i32, buttons: u16, pressure: f64, time_stamp: Option<f64>) -> PointerMove {
    PointerMove { pointer_id, kind, buttons, pressure, time_stamp }
}

#[test]
fn released_unseen_the_mouse_with_no_button_held_the_pen_hovering() {
    use PointerKind::*;
    let mouse = held(Mouse, 1, false, true);
    assert!(released_unseen(&mouse, &moved(Mouse, 1, 0, 0., None), false));
    assert!(!released_unseen(&mouse, &moved(Mouse, 1, 1, 0.5, None), false));
    let pen = held(Pen, 5, true, true);
    assert!(released_unseen(&pen, &moved(Pen, 5, 0, 0., None), false));
    assert!(released_unseen(&pen, &moved(Pen, 9, 0, 0., None), false), "one pen, whatever its pointer id");
    assert!(!released_unseen(&pen, &moved(Pen, 5, 1, 0.3, None), false), "writing");
    assert!(!released_unseen(&pen, &moved(Pen, 5, 0, 0.3, None), false), "pressure: still on the glass");
    // Another kind of pointer says nothing about it; a finger does not hover.
    assert!(!released_unseen(&pen, &moved(Mouse, 1, 0, 0., None), false));
    assert!(!released_unseen(&held(Touch, 3, false, true), &moved(Touch, 3, 0, 0., None), false));
}

#[test]
fn released_unseen_not_while_the_contact_is_down_nor_by_a_move_sent_before_the_press() {
    use PointerKind::*;
    let pen = HeldGesture { down_at: Some(2000.), ..held(Pen, 5, true, true) };
    let hover = |t| moved(Pen, 1, 0, 0., t);
    // The gesture's own contact is still down: a last hover move that arrives after the press ends nothing.
    assert!(!released_unseen(&pen, &hover(Some(2010.)), true));
    assert!(released_unseen(&pen, &hover(Some(2010.)), false), "its contact is gone, or none is known");
    // A hover sent before the press (it waited behind it) says nothing about the release.
    assert!(!released_unseen(&pen, &hover(Some(1990.)), false));
    assert!(!released_unseen(&pen, &hover(Some(2000.)), false));
    assert!(released_unseen(&pen, &hover(None), false), "no time known");
    // The mouse alike: a move from before the press is not its release.
    let mouse = HeldGesture { down_at: Some(2000.), ..held(Mouse, 1, false, true) };
    assert!(!released_unseen(&mouse, &moved(Mouse, 1, 0, 0., Some(1999.)), false));
    assert!(released_unseen(&mouse, &moved(Mouse, 1, 0, 0., Some(2500.)), false));
}

// ---------------------------------------------------------------------------
// A pen is a mouse in every tool that is not 펜 / 지우개 (web/tests/annotation-ink.test.ts)
// ---------------------------------------------------------------------------

/// A press with no tool by `pointer`, `touch` as the viewer sets it (finger_pointer).
fn by<'a>(pointer: PointerKind) -> PressInput<'a> {
    PressInput { pointer: Some(pointer), touch: finger_pointer(pointer), ..Default::default() }
}

#[test]
fn only_a_finger_is_imprecise_a_pen_has_the_mouses_hit_slop() {
    assert!(finger_pointer(PointerKind::Touch));
    assert!(!finger_pointer(PointerKind::Pen));
    assert!(!finger_pointer(PointerKind::Mouse));
    assert_eq!(slop_for(1000., 500., finger_pointer(PointerKind::Pen)).px, HIT_SLOP_PX);
    assert_eq!(slop_for(1000., 500., finger_pointer(PointerKind::Touch)).px, TOUCH_HIT_SLOP_PX);
}

#[test]
fn a_pens_drag_moves_an_unselected_item_at_once_a_finger_selects_it_first() {
    use PointerKind::*;
    let line = line();
    let on = |pointer| PressInput { item: Some(&line), ..by(pointer) };
    assert_eq!(press_plan(&on(Pen)), PressPlan::Select { item: &line, moves: true });
    assert_eq!(press_plan(&on(Mouse)), PressPlan::Select { item: &line, moves: true });
    assert_eq!(press_plan(&on(Touch)), PressPlan::Select { item: &line, moves: false });
    assert_eq!(press_plan(&PressInput { selected: true, ..on(Touch) }), PressPlan::Select { item: &line, moves: true });
    // Whatever `touch` says: the pointer kind decides.
    assert_eq!(press_plan(&PressInput { touch: true, ..on(Pen) }), PressPlan::Select { item: &line, moves: true });
}

#[test]
fn a_pen_draws_the_shapes_and_the_marquee_like_the_mouse_live_after_the_drag_threshold() {
    use PointerKind::*;
    let line = line();
    assert_eq!(press_plan(&PressInput { tool: Tool::Rect, ..by(Pen) }), PressPlan::Draw { tool: Tool::Rect, immediate: false });
    assert_eq!(press_plan(&PressInput { tool: Tool::Rect, ..by(Touch) }), PressPlan::Draw { tool: Tool::Rect, immediate: true });
    assert_eq!(press_plan(&PressInput { tool: Tool::Memo, ..by(Pen) }), PressPlan::Draw { tool: Tool::Memo, immediate: true }, "a click tool");
    assert_eq!(press_plan(&PressInput { tool: Tool::Marquee, ..by(Pen) }), PressPlan::Marquee { add: false, immediate: false });
    assert_eq!(press_plan(&PressInput { tool: Tool::Marquee, ..by(Touch) }), PressPlan::Marquee { add: false, immediate: true });
    let on_handle = PressInput { target: PressTarget::Handle(Handle::Se), item: Some(&line), selected: true, ..by(Pen) };
    assert_eq!(press_plan(&on_handle), PressPlan::Resize { item: &line, handle: Handle::Se });
}

#[test]
fn a_pen_on_empty_area_with_no_tool_selects_a_region_by_a_plain_drag() {
    assert_eq!(press_plan(&by(PointerKind::Pen)), PressPlan::Region);
    assert_eq!(press_plan(&by(PointerKind::Touch)), PressPlan::Region);
}
