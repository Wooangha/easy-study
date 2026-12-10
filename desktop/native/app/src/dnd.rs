//! Drag and drop in the library (DESIGN §18): lectures onto lectures (before or after them, in their section), onto
//! a section's heading (into it), onto a course of the tree (into it) or onto 미분류; courses and groups within the
//! tree (before or after a row, or into a group); sections within their course. Every drop is an organizer move
//! (organize.rs), shown at once.
//!
//! GPUI tells every row a drag passes over (`on_drag_move`); the row the pointer is in works out where the drop would
//! land and marks it (a line before or after it, or the row lit up); the drop performs that move.

use es_core::layout::{CourseMove, GroupMove, LectureMove, Parent, UnitMove, UnitTarget, children_of, is_within, parent_of};
use es_core::organizer::{Move, Op};
use es_core::types::LayoutItem;
use es_core::units::{loose_doc_ids, unit_of};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::workspace::{Shelf, Workspace};

/// What is being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dragged {
    Lecture { doc_id: String, title: String },
    Course { course_id: String, title: String },
    Group { group_id: String, title: String },
    Unit { course_id: String, unit_id: String, title: String },
}

impl Dragged {
    fn title(&self) -> &str {
        match self {
            Dragged::Lecture { title, .. } | Dragged::Course { title, .. } | Dragged::Group { title, .. } | Dragged::Unit { title, .. } => title,
        }
    }
}

/// A row something can be dropped on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Lecture(String),
    Unit(String, String),
    TreeCourse(String),
    TreeGroup(String),
    Uncategorized,
}

/// How the row shows where the drop lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Before,
    After,
    Into,
}

/// Where a drop would land now, and the move it makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub row: Row,
    pub mark: Mark,
    pub op: Op,
}

/// What follows the pointer. GPUI draws it where the dragged row would be (the pointer at the same place in it), so
/// the pill is moved by that offset to sit at the pointer.
pub struct DragPreview {
    title: SharedString,
    offset: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pill = div()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_md()
            .child(self.title.clone());
        div().pl(self.offset.x + px(8.)).pt(self.offset.y + px(8.)).child(pill)
    }
}

/// `.on_drag` for a row: what it drags and its preview.
pub fn preview(dragged: &Dragged, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
    let title = SharedString::from(dragged.title().to_string());
    cx.new(|_| DragPreview { title, offset })
}

fn next_after<T: PartialEq + Clone>(list: &[T], item: &T) -> Option<T> {
    let at = list.iter().position(|x| x == item)?;
    list.get(at + 1).cloned()
}

impl Workspace {
    /// Where `dragged` lands on `row` with the pointer at `rel` (0 = its top, 1 = its bottom); None: not there.
    pub fn spot(&self, dragged: &Dragged, row: &Row, rel: f32) -> Option<Spot> {
        let upper = rel < 0.5;
        let (mark, op) = match (dragged, row) {
            (Dragged::Lecture { doc_id, .. }, Row::Lecture(target)) => {
                if doc_id == target {
                    return None;
                }
                let course = self.courses().iter().find(|c| c.doc_ids.contains(target));
                let Some(course) = course else {
                    // A lecture of 미분류: its order is not kept, so it is the same as dropping on 미분류.
                    return self.spot(dragged, &Row::Uncategorized, rel).map(|s| Spot { row: row.clone(), mark: Mark::Before, ..s });
                };
                let unit = unit_of(&course.units, target);
                let list = match unit {
                    Some(u) => u.doc_ids.clone(),
                    None => loose_doc_ids(&course.doc_ids, &course.units),
                };
                let before = if upper { Some(target.clone()) } else { next_after(&list, target) };
                let unit = match unit {
                    Some(u) => UnitTarget::Unit(u.id.clone()),
                    None => UnitTarget::Loose,
                };
                let mv = LectureMove { doc_id: doc_id.clone(), course_id: Some(course.id.clone()), before_doc_id: before, unit };
                (if upper { Mark::Before } else { Mark::After }, Op::Move(Move::Lecture(mv)))
            }
            (Dragged::Lecture { doc_id, .. }, Row::Unit(course_id, unit_id)) => {
                let mv = LectureMove { doc_id: doc_id.clone(), course_id: Some(course_id.clone()), before_doc_id: None, unit: UnitTarget::Unit(unit_id.clone()) };
                (Mark::Into, Op::Move(Move::Lecture(mv)))
            }
            (Dragged::Lecture { doc_id, .. }, Row::TreeCourse(course_id)) => {
                let mv = LectureMove { doc_id: doc_id.clone(), course_id: Some(course_id.clone()), before_doc_id: None, unit: UnitTarget::Auto };
                (Mark::Into, Op::Move(Move::Lecture(mv)))
            }
            (Dragged::Lecture { doc_id, .. }, Row::Uncategorized) => {
                let mv = LectureMove { doc_id: doc_id.clone(), course_id: None, before_doc_id: None, unit: UnitTarget::Auto };
                (Mark::Into, Op::Move(Move::Lecture(mv)))
            }
            (Dragged::Unit { course_id, unit_id, .. }, Row::Unit(target_course, target)) => {
                if course_id != target_course || unit_id == target {
                    return None;
                }
                let course = self.courses().iter().find(|c| &c.id == course_id)?;
                let ids: Vec<String> = course.units.iter().map(|u| u.id.clone()).collect();
                let before = if upper { Some(target.clone()) } else { next_after(&ids, target) };
                let mv = UnitMove { course_id: course_id.clone(), unit_id: unit_id.clone(), before_unit_id: before };
                (if upper { Mark::Before } else { Mark::After }, Op::Move(Move::Unit(mv)))
            }
            (Dragged::Course { .. } | Dragged::Group { .. }, Row::TreeCourse(_) | Row::TreeGroup(_)) => self.tree_spot(dragged, row, rel)?,
            _ => return None,
        };
        Some(Spot { row: row.clone(), mark, op })
    }

    /// A course or a group over a row of the tree: before or after it in its parent, or into a group (its middle).
    fn tree_spot(&self, dragged: &Dragged, row: &Row, rel: f32) -> Option<(Mark, Op)> {
        let layout = &self.lib.layout;
        let (item, target) = match (dragged, row) {
            (Dragged::Course { course_id, .. }, Row::TreeCourse(t)) => (LayoutItem::Course(course_id.clone()), LayoutItem::Course(t.clone())),
            (Dragged::Course { course_id, .. }, Row::TreeGroup(t)) => (LayoutItem::Course(course_id.clone()), LayoutItem::Group(t.clone())),
            (Dragged::Group { group_id, .. }, Row::TreeCourse(t)) => (LayoutItem::Group(group_id.clone()), LayoutItem::Course(t.clone())),
            (Dragged::Group { group_id, .. }, Row::TreeGroup(t)) => (LayoutItem::Group(group_id.clone()), LayoutItem::Group(t.clone())),
            _ => return None,
        };
        if item == target {
            return None;
        }
        let parent = match parent_of(layout, &target) {
            Parent::Top => None,
            Parent::Group(g) => Some(g),
            Parent::Nowhere => return None,
        };
        let (mark, into, before) = match &target {
            LayoutItem::Group(g) if (0.25..=0.75).contains(&rel) => (Mark::Into, Some(g.clone()), None),
            _ if rel < 0.5 => (Mark::Before, parent.clone(), Some(target.clone())),
            _ => {
                // After a group that is open would put it after everything shown inside: into its start instead is
                // what the line would suggest, so only a folded group (or a course) takes "after".
                if let LayoutItem::Group(g) = &target
                    && !self.is_collapsed(&es_core::layout::collapse_key::group(g))
                {
                    let first = children_of(layout, Some(g)).first().cloned();
                    (Mark::After, Some(g.clone()), first)
                } else {
                    (Mark::After, parent.clone(), next_after(children_of(layout, parent.as_deref()), &target))
                }
            }
        };
        // A group never goes into itself or a group inside it.
        if let (LayoutItem::Group(moving), Some(into)) = (&item, &into)
            && (into == moving || is_within(layout, into, moving))
        {
            return None;
        }
        let op = match item {
            LayoutItem::Course(course_id) => Op::Move(Move::Course(CourseMove { course_id, group_id: into, before })),
            LayoutItem::Group(group_id) => Op::Move(Move::Group(GroupMove { group_id, parent_id: into, before })),
        };
        Some((mark, op))
    }

    /// Drops `dragged` on `row` at `rel` (what the drop listeners and the tests call).
    pub fn drop_at(&mut self, dragged: &Dragged, row: &Row, rel: f32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.drop_spot = None;
        let Some(spot) = self.spot(dragged, row, rel) else {
            cx.notify();
            return false;
        };
        // A lecture dropped on a course of the tree: that course is shown, as in the web client.
        if let (Dragged::Lecture { .. }, Row::TreeCourse(id)) = (dragged, row) {
            self.choose_shelf(Shelf::Course(id.clone()), cx);
        }
        self.organize(spot.op, window, cx);
        true
    }

    pub(crate) fn mark_of(&self, row: &Row) -> Option<Mark> {
        self.drop_spot.as_ref().filter(|s| &s.row == row).map(|s| s.mark)
    }
}

/// Makes `element` (a row) a drop target: it marks where a drag over it would land and makes the move on a drop.
pub fn droppable(element: Stateful<Div>, row: Row, ws: &Workspace, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let mark = ws.mark_of(&row);
    let accent = cx.theme().ring;
    let (moved, dropped) = (row.clone(), row);
    element
        .relative()
        .on_drag_move::<Dragged>(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
            let bounds = event.bounds;
            let mine = this.drop_spot.as_ref().is_some_and(|s| s.row == moved);
            if !bounds.contains(&event.event.position) {
                if mine {
                    this.drop_spot = None;
                    cx.notify();
                }
                return;
            }
            let rel = ((event.event.position.y - bounds.top()) / bounds.size.height).clamp(0., 1.);
            let spot = this.spot(event.drag(cx), &moved, rel);
            if spot != this.drop_spot && (spot.is_some() || mine) {
                this.drop_spot = spot;
                cx.notify();
            }
        }))
        .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
            match this.drop_spot.take() {
                Some(spot) if spot.row == dropped => {
                    if let (Dragged::Lecture { .. }, Row::TreeCourse(id)) = (dragged, &dropped) {
                        this.choose_shelf(Shelf::Course(id.clone()), cx);
                    }
                    this.organize(spot.op, window, cx);
                }
                _ => cx.notify(),
            }
        }))
        .when(mark == Some(Mark::Into), |e| {
            e.child(div().absolute().inset_0().rounded_md().border_2().border_color(accent).bg(accent.opacity(0.08)))
        })
        .when(matches!(mark, Some(Mark::Before | Mark::After)), |e| {
            let line = div().absolute().left_0().right_0().h(px(2.)).bg(accent);
            e.child(if mark == Some(Mark::Before) { line.top(px(-1.)) } else { line.bottom(px(-1.)) })
        })
}
