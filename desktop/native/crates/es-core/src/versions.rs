//! 새 버전 올리기 (DESIGN §28) on the client (web/src/lib/versionPlan.ts): the 새 버전 확인 dialog's sections from a
//! VersionPlan, the slide numbers of the old deck carried into the new one (the remembered position), and the
//! viewer's banner of changed slides.

use std::collections::BTreeMap;

use crate::types::{DeckChange, SlideChangeKind, VersionPlan};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub same: usize,
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedSlide {
    pub slide: u32,
    pub from: u32,
    pub moved: bool,
}

/// The dialog's sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanView {
    pub counts: Counts,
    /// No slide changed, was added or dropped (the same PDF again, or only renumbered): "바뀐 장이 없어요".
    pub unchanged: bool,
    /// New slides whose content differs from the old slide they continue (old thumb → new thumb).
    pub changed: Vec<ChangedSlide>,
    /// New slides without an old counterpart.
    pub added: Vec<u32>,
    /// Old slides without a counterpart, ascending.
    pub removed: Vec<u32>,
    /// What the student has on the removed slides (필기 items, memos), when any.
    pub kept_on_removed: Option<(u32, u32)>,
    pub questions_moved: u32,
    /// Probably another lecture's PDF: the dialog warns.
    pub unrelated: bool,
}

pub fn plan_view(plan: &VersionPlan) -> PlanView {
    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut same = 0;
    for s in &plan.slides {
        match (s.change, s.from) {
            (SlideChangeKind::New, _) | (_, None) => added.push(s.slide),
            (SlideChangeKind::Changed, Some(from)) => changed.push(ChangedSlide { slide: s.slide, from, moved: s.moved }),
            _ => same += 1,
        }
    }
    let mut removed = plan.removed.clone();
    removed.sort_unstable();
    let on = plan.on_removed;
    PlanView {
        counts: Counts { same, changed: changed.len(), added: added.len(), removed: removed.len() },
        unchanged: changed.is_empty() && added.is_empty() && removed.is_empty(),
        changed,
        added,
        removed,
        kept_on_removed: (on.items > 0 || on.memos > 0).then_some((on.items, on.memos)),
        questions_moved: on.questions,
        unrelated: plan.unrelated,
    }
}

/// old_to_new[old - 1] = the new number of an old slide (None = dropped), from the plan (the apply's DeckMap).
pub fn old_to_new_of(plan: &VersionPlan) -> Vec<Option<u32>> {
    let mut out = vec![None; plan.old_page_count as usize];
    for s in &plan.slides {
        if let Some(from) = s.from
            && from >= 1
            && (from as usize) <= out.len()
        {
            out[from as usize - 1] = Some(s.slide);
        }
    }
    out
}

/// Where an old slide is in the new deck: its new number, or for a dropped slide the nearest kept one (the closest
/// preceding old slide that survived, else the closest following, else 1). Beyond the old deck: its last slide.
pub fn remap_slide(slide: u32, old_to_new: &[Option<u32>]) -> u32 {
    let n = old_to_new.len();
    if n == 0 {
        return 1;
    }
    let at = (slide as usize).clamp(1, n);
    if let Some(kept) = old_to_new[at - 1] {
        return kept;
    }
    old_to_new[..at - 1].iter().rev().chain(&old_to_new[at..]).find_map(|v| *v).unwrap_or(1)
}

/// The remembered slide (slide, deck rev) after a swap to deck `rev`: remapped once. None (leave it) when it is
/// already numbered in that deck or a later one.
pub fn remap_remembered(stored: Option<(u32, u32)>, rev: u32, old_to_new: &[Option<u32>]) -> Option<(u32, u32)> {
    let (slide, at) = stored?;
    (at < rev).then(|| (remap_slide(slide, old_to_new), rev))
}

/// The banner's slides (current numbering): changed and added, ascending.
pub fn change_slides(change: &DeckChange) -> Vec<u32> {
    let mut out: Vec<u32> = change.changed.iter().chain(&change.added).copied().collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// A slide's badge after a swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Changed,
    Added,
}

/// The 수정 / 새로 badge of each such slide.
pub fn change_badges(change: &DeckChange) -> BTreeMap<u32, Badge> {
    let mut out = BTreeMap::new();
    for s in &change.changed {
        out.insert(*s, Badge::Changed);
    }
    for s in &change.added {
        out.insert(*s, Badge::Added);
    }
    out
}

/// The banner shows until it is dismissed for this swap (`seen_rev` = its rev).
pub fn banner_shown(change: Option<&DeckChange>, seen_rev: Option<u32>) -> bool {
    change.is_some_and(|c| seen_rev != Some(c.rev))
}

/// ‹ › of the banner: the next (or previous) slide of `list` after `focused`, wrapping around; None for none.
pub fn step_slide(list: &[u32], focused: u32, dir: i32) -> Option<u32> {
    if dir > 0 {
        list.iter().copied().find(|s| *s > focused).or(list.first().copied())
    } else {
        list.iter().rev().copied().find(|s| *s < focused).or(list.last().copied())
    }
}
