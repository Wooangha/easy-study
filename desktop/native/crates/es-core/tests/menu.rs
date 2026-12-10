//! Where the item menu goes (es_core::menu), the cases of web/tests/annotation-menu.test.ts: from the items' boxes as
//! drawn, below when the visible viewer has room, else above, never over a memo card, inside the visible part of the
//! slide sideways, inside the bottom edge of a shape taller than the view.

use es_core::menu::*;

/// A 1000 × 600 slide whose whole height is visible, in a viewer 1040 px wide.
const SLIDE: PxRect = PxRect { left: 0., top: 0., right: 1000., bottom: 600. };
const VIEW: PxRect = PxRect { left: -20., top: -10., right: 1020., bottom: 610. };
const MENU: PxSize = PxSize { width: 300., height: 40. };

fn px(left: f64, top: f64, w: f64, h: f64) -> PxRect {
    PxRect { left, top, right: left + w, bottom: top + h }
}

fn menu_box(p: &MenuPlace) -> PxRect {
    px(p.left, p.top, MENU.width, MENU.height)
}

fn place(item: PxRect, slide: PxRect, view: PxRect, outside: bool) -> MenuPlace {
    place_item_menu(&MenuPlaceInput { item, slide, view, menu: MENU, outside })
}

#[test]
fn below_the_item_8_px_under_it_starting_at_its_left_edge() {
    let item = px(100., 100., 200., 50.);
    let p = place(item, SLIDE, VIEW, false);
    assert_eq!(p, MenuPlace { side: MenuSide::Below, left: 100., top: 150. + MENU_GAP_PX });
    assert!(!overlaps_px(&menu_box(&p), &item));
}

#[test]
fn a_memo_card_dragged_to_the_bottom_edge_gets_its_menu_above_it_never_covering_it() {
    // The card's anchor may say y = 0.98, but the card is drawn 170 px tall ending at the slide's bottom.
    let card = px(700., 430., 240., 170.);
    let p = place(card, SLIDE, VIEW, true);
    assert_eq!(p.side, MenuSide::Above);
    assert_eq!(p.top, 430. - MENU_GAP_PX - MENU.height);
    assert!(!overlaps_px(&menu_box(&p), &card));
    // And it stays inside the slide sideways: the card's left (700) + 300 would run past the right edge.
    assert_eq!(p.left, 700.);
    let wide = place(px(850., 430., 140., 170.), SLIDE, VIEW, true);
    assert_eq!(wide.left, 1000. - MENU.width);
}

#[test]
fn no_room_below_and_none_above_a_shape_sits_inside_its_bottom_edge_a_memo_takes_the_side_with_more_room() {
    let tall = px(100., -100., 300., 800.); // taller than the whole view
    let shape = place(tall, SLIDE, VIEW, false);
    assert_eq!(shape.side, MenuSide::Inside);
    assert_eq!(shape.top, 700. - MENU_GAP_PX - MENU.height);
    let card = px(100., 20., 240., 560.); // a card as tall as the view, 30 px from the top, 30 px from the bottom
    let memo = place(card, SLIDE, VIEW, true);
    assert_eq!(memo.side, MenuSide::Below);
    assert_eq!(memo.top, 580. + MENU_GAP_PX);
    assert!(!overlaps_px(&menu_box(&memo), &card));
    let near_bottom = place(px(100., 60., 240., 550.), SLIDE, VIEW, true);
    assert_eq!(near_bottom.side, MenuSide::Above);
    assert!(!overlaps_px(&menu_box(&near_bottom), &px(100., 60., 240., 550.)));
}

#[test]
fn the_visible_part_of_the_viewer_decides_too() {
    // The view shows the slide's middle: an item at the bottom of it still gets its menu above.
    let scrolled = PxRect { left: -20., top: 200., right: 1020., bottom: 560. };
    assert_eq!(place(px(100., 540., 200., 40.), SLIDE, scrolled, false).side, MenuSide::Above);
    assert_eq!(place(px(100., 210., 200., 40.), SLIDE, scrolled, false).side, MenuSide::Below);
}

#[test]
fn inside_the_slide_first_and_a_slide_too_small_for_either_hangs_the_menu_over_its_edge() {
    // The viewer shows 200 px of gap / next slide under this slide: the menu still stays on the slide, above the item.
    let tall = PxRect { left: -20., top: -10., right: 1020., bottom: 810. };
    assert_eq!(place(px(100., 550., 200., 40.), SLIDE, tall, false).side, MenuSide::Above);
    // A memo card clipped by the slide's bottom edge (its box runs past it): above as well, never in the gap.
    let clipped = place(px(100., 505., 240., 185.), SLIDE, tall, true);
    assert_eq!((clipped.side, clipped.top), (MenuSide::Above, 505. - MENU_GAP_PX - MENU.height));
    // A zoomed-out slide 60 px tall with an item filling it: no room inside the slide either way → below by the viewer.
    let tiny = PxRect { left: 0., top: 300., right: 100., bottom: 360. };
    let over = place(px(5., 305., 90., 50.), tiny, tall, false);
    assert_eq!((over.side, over.top), (MenuSide::Below, 355. + MENU_GAP_PX));
}

#[test]
fn sideways_clamped_to_the_visible_part_of_the_slide() {
    let zoomed = PxRect { left: -400., top: 0., right: 1600., bottom: 600. }; // the slide is 2000 px wide
    let big_slide = PxRect { left: 0., top: 0., right: 2000., bottom: 600. };
    // An item left of the visible part: the menu starts at the view's left edge.
    assert_eq!(place(px(-800., 100., 100., 40.), big_slide, zoomed, false).left, 0.);
    assert_eq!(place(px(-100., 100., 100., 40.), big_slide, PxRect { left: -300., ..zoomed }, false).left, 0.);
    assert_eq!(place(px(300., 100., 100., 40.), big_slide, PxRect { left: 200., ..zoomed }, false).left, 300.);
    // An item near the right edge of the view: pulled in so the menu stays visible.
    assert_eq!(place(px(1500., 100., 100., 40.), big_slide, zoomed, false).left, 1600. - MENU.width);
    // A pane narrower than the menu: the menu starts at the left and is given the visible width to wrap in.
    let narrow = PxRect { left: 0., top: 0., right: 250., bottom: 400. };
    assert_eq!(place(px(100., 100., 100., 40.), narrow, narrow, false).left, 0.);
    assert_eq!(menu_max_width(&narrow, &narrow), 250.);
    assert_eq!(menu_max_width(&SLIDE, &VIEW), 1000.);
    assert_eq!(menu_max_width(&big_slide, &zoomed), 1600.);
}

#[test]
fn union_px_and_overlaps_px() {
    assert_eq!(union_px(&[]), None);
    assert_eq!(union_px(&[px(10., 20., 30., 40.), px(0., 50., 100., 5.)]), Some(PxRect { left: 0., top: 20., right: 100., bottom: 60. }));
    assert!(!overlaps_px(&px(0., 0., 10., 10.), &px(10., 0., 10., 10.)));
    assert!(overlaps_px(&px(0., 0., 10., 10.), &px(9., 9., 10., 10.)));
}
