//! 새 버전 올리기 on the client (es_core::versions), the cases of web/tests/versions.test.ts.

use es_core::types::{AnnotationColor, AnnotationItem, DeckChange, ItemKind, OnRemoved, RegionRect, SlideChangeKind, VersionPlan, VersionPlanSlide};
use es_core::versions::{
    Badge, ChangedSlide, Counts, RemovedRow, RemovedText, banner_shown, removed_item_text, removed_rows, change_badges, change_slides, old_to_new_of, plan_view, remap_remembered, remap_slide, step_slide};

fn slide(slide: u32, from: Option<u32>, change: SlideChangeKind, moved: bool) -> VersionPlanSlide {
    VersionPlanSlide { slide, from, change, moved }
}

/// 5 old slides → 5 new: 1 same, 2 changed, 3 dropped, 4 same but moved after 5 (changed), a new slide 3.
fn plan() -> VersionPlan {
    use SlideChangeKind::*;
    VersionPlan {
        from_rev: 0,
        old_page_count: 5,
        new_page_count: 5,
        slides: vec![
            slide(1, Some(1), Same, false),
            slide(2, Some(2), Changed, false),
            slide(3, None, New, false),
            slide(4, Some(5), Same, false),
            slide(5, Some(4), Changed, true),
        ],
        removed: vec![3],
        unrelated: false,
        on_removed: OnRemoved { items: 2, memos: 1, questions: 3 },
    }
}

#[test]
fn plan_view_counts_the_changed_new_and_removed_slides_and_what_sits_on_them() {
    let view = plan_view(&plan());
    assert_eq!(view.counts, Counts { same: 2, changed: 2, added: 1, removed: 1 });
    assert!(!view.unchanged);
    assert_eq!(view.changed, [ChangedSlide { slide: 2, from: 2, moved: false }, ChangedSlide { slide: 5, from: 4, moved: true }]);
    assert_eq!(view.added, [3]);
    assert_eq!(view.removed, [3]);
    assert_eq!(view.kept_on_removed, Some((2, 1)));
    assert_eq!(view.questions_moved, 3);
    assert!(!view.unrelated);
}

#[test]
fn the_same_pdf_again_is_unchanged() {
    let same = VersionPlan {
        from_rev: 2,
        old_page_count: 3,
        new_page_count: 3,
        slides: (1..=3).map(|n| slide(n, Some(n), SlideChangeKind::Same, false)).collect(),
        removed: vec![],
        unrelated: false,
        on_removed: OnRemoved::default(),
    };
    let view = plan_view(&same);
    assert_eq!(view.counts, Counts { same: 3, changed: 0, added: 0, removed: 0 });
    assert!(view.unchanged);
    assert_eq!(view.kept_on_removed, None);
    assert_eq!(view.questions_moved, 0);
}

#[test]
fn another_lecture_is_unrelated_with_the_removed_slides_ascending() {
    let view = plan_view(&VersionPlan {
        slides: vec![slide(1, None, SlideChangeKind::New, false)],
        removed: vec![5, 1, 3],
        unrelated: true,
        on_removed: OnRemoved { items: 0, memos: 4, questions: 0 },
        ..plan()
    });
    assert!(view.unrelated);
    assert_eq!(view.removed, [1, 3, 5]);
    assert_eq!(view.kept_on_removed, Some((0, 4)));
}

#[test]
fn old_slide_numbers_into_the_new_deck() {
    let map = old_to_new_of(&plan());
    assert_eq!(map, [Some(1), Some(2), None, Some(5), Some(4)]);
    assert_eq!(remap_slide(1, &map), 1);
    assert_eq!(remap_slide(4, &map), 5);
    assert_eq!(remap_slide(5, &map), 4);
    assert_eq!(remap_slide(3, &map), 2, "old 3 dropped: old 2 is the closest preceding one kept");
    assert_eq!(remap_slide(1, &[None, None, Some(7)]), 7, "nothing kept before: the following one");
    assert_eq!(remap_slide(2, &[None, None]), 1, "nothing kept at all");
    assert_eq!(remap_slide(9, &map), 4, "beyond the old deck: its last slide");
    assert_eq!(remap_slide(0, &map), 1);
    assert_eq!(remap_slide(3, &[]), 1);
    assert_eq!(remap_remembered(Some((4, 0)), 1, &map), Some((5, 1)));
    assert_eq!(remap_remembered(Some((4, 1)), 1, &map), None, "already numbered in the new deck");
    assert_eq!(remap_remembered(None, 1, &map), None);
}

#[test]
fn the_banner() {
    let change = DeckChange {
        rev: 3,
        at: "2026-10-02T10:00:00.000Z".into(),
        kind: "apply".into(),
        from_file_name: "L7.pdf".into(),
        changed: vec![9, 2],
        added: vec![5],
        removed: vec![4],
        undoable: true,
    };
    assert_eq!(change_slides(&change), [2, 5, 9]);
    assert_eq!(change_badges(&change).into_iter().collect::<Vec<_>>(), [(2, Badge::Changed), (5, Badge::Added), (9, Badge::Changed)]);
    assert!(!banner_shown(None, None));
    assert!(banner_shown(Some(&change), None));
    assert!(!banner_shown(Some(&change), Some(3)));
    assert!(banner_shown(Some(&change), Some(2)));
    let list = [2, 5, 9];
    assert_eq!(step_slide(&list, 1, 1), Some(2));
    assert_eq!(step_slide(&list, 2, 1), Some(5));
    assert_eq!(step_slide(&list, 9, 1), Some(2));
    assert_eq!(step_slide(&list, 6, -1), Some(5));
    assert_eq!(step_slide(&list, 2, -1), Some(9));
    assert_eq!(step_slide(&[], 3, 1), None);
}

#[test]
fn removed_slides_show_the_first_line_of_a_text_and_the_strokes_as_one_row() {
    let item = |id: &str, color: AnnotationColor, kind: ItemKind| AnnotationItem { id: id.into(), color, created_at: "2026-10-02T10:00:00.000Z".into(), updated_at: String::new(), recorded_at: None, kind };
    let rect = RegionRect { x: 0., y: 0., w: 0.1, h: 0.1 };
    let mut memo = es_core::annotations::new_memo(
        es_core::annotations::ItemSeed { id: "an-0000000000a1".into(), color: AnnotationColor::Pink, created_at: "2026-10-02T10:00:00.000Z".into(), recorded_at: None },
        es_api_point(),
    );
    if let ItemKind::Memo { text, .. } = &mut memo.kind {
        *text = "\n  첫 줄 \n둘째".into();
    }
    assert_eq!(removed_item_text(&memo), Some("첫 줄"));
    let mut blank = memo.clone();
    if let ItemKind::Memo { text, .. } = &mut blank.kind {
        *text = "   ".into();
    }
    assert_eq!(removed_item_text(&blank), None);
    let square = item("an-0000000000a2", AnnotationColor::Blue, ItemKind::Rect { rect });
    assert_eq!(removed_item_text(&square), None);

    let ink = |id: &str, color| item(id, color, ItemKind::Ink { rect, width: 0.003, pts: String::new() });
    let band = item("an-00000000000c", AnnotationColor::Yellow, ItemKind::Highlight { rect });
    let items = [ink("an-00000000000a", AnnotationColor::Black), band, ink("an-00000000000b", AnnotationColor::Red), memo.clone()];
    let rows = removed_rows(&items);
    assert_eq!(
        rows,
        [
            RemovedRow { key: "an-00000000000c", color: AnnotationColor::Yellow, text: RemovedText::Kind("highlight") },
            RemovedRow { key: "an-0000000000a1", color: AnnotationColor::Pink, text: RemovedText::Text("첫 줄") },
            RemovedRow { key: "ink", color: AnnotationColor::Black, text: RemovedText::Ink(2) },
        ]
    );
}

fn es_api_point() -> es_core::types::ImagePoint {
    es_core::types::ImagePoint { x: 0., y: 0. }
}
