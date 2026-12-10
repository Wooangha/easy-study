//! 질문 표시 (DESIGN §25; web/src/lib/annotations/markers.ts): where a question with a slide-region attachment was
//! asked. Derived from the notes (every Q&A grouped by slide) and the loaded slide documents (items and hidden
//! markers) — nothing is stored for a marker but its hidden key. One linear pass over the notes.

use std::collections::{BTreeMap, HashMap};

use crate::annotations::item_bounds;
use crate::notes::first_line;
use crate::types::{AttachmentKind, MarkerKey, NotesResponse, RegionRect, SlideAnnotations};

/// The chars of a question's first line on a marker.
pub const MARKER_LABEL_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq)]
pub struct MarkerQuestion {
    pub key: MarkerKey,
    /// The question's first line (None: sent with attachments only — "(첨부만 보냄)").
    pub label: Option<String>,
    pub created_at: String,
}

/// One badge on a slide: the questions asked about the same item or the same region, newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionMarker {
    /// The newest question's key (what the badge opens).
    pub key: MarkerKey,
    pub rect: RegionRect,
    /// The newest question's label.
    pub label: Option<String>,
    pub created_at: String,
    /// The item the attachment was made from, when it is still on the slide (the marker then follows it).
    pub item_id: Option<String>,
    /// That item's type: a memo shows its dot on the card itself, other items at their bounds' top-right corner.
    pub item_type: Option<&'static str>,
    pub questions: Vec<MarkerQuestion>,
}

impl QuestionMarker {
    pub fn count(&self) -> usize {
        self.questions.len()
    }

    /// Its stable id on its slide (which marker is lit): its newest question's key.
    pub fn id(&self) -> String {
        format!("{}:{}:{}", self.key.session_id, self.key.message_id, self.key.attachment_id)
    }
}

/// The markers of every loaded slide: for every region attachment of every question in the notes, a marker on the
/// attachment's slide (not the question's — the region may be on another slide), anchored to the item it was made
/// from when that item is still there, else to the attachment's rect; hidden keys are left out; questions on one
/// anchor stack into one marker. Slides whose document is not loaded get nothing (their hidden keys are unknown).
/// Empty when the setting is off. Each slide's markers top to bottom, then left to right.
pub fn derive_markers<'a>(
    notes: Option<&NotesResponse>,
    doc_for: impl Fn(u32) -> Option<&'a SlideAnnotations>,
    enabled: bool,
) -> BTreeMap<u32, Vec<QuestionMarker>> {
    let mut out = BTreeMap::new();
    let Some(notes) = notes.filter(|_| enabled) else { return out };
    // Per slide, the anchors in the order first seen.
    let mut groups: BTreeMap<u32, (Vec<String>, HashMap<String, QuestionMarker>)> = BTreeMap::new();
    for group in &notes.slides {
        for entry in &group.entries {
            let question = &entry.question;
            for a in &question.attachments {
                // A region whose slide a new version dropped (DESIGN §28) has no place on the slide it now names.
                let (Some(slide), Some(rect)) = (a.slide.filter(|&s| s > 0), a.rect) else { continue };
                if a.kind != AttachmentKind::Region || a.removed_from.is_some() {
                    continue;
                }
                let Some(doc) = doc_for(slide) else { continue };
                let key = MarkerKey { session_id: entry.session_id.clone(), message_id: question.id.clone(), attachment_id: a.id.clone() };
                if doc.hidden_markers.contains(&key) {
                    continue;
                }
                let item = a.annotation.as_ref().and_then(|x| doc.items.iter().find(|it| it.id == x.id));
                let rect = item.map_or(rect, item_bounds);
                let anchor = match item {
                    Some(item) => format!("item:{}", item.id),
                    None => format!("rect:{},{},{},{}", rect.x, rect.y, rect.w, rect.h),
                };
                let label = Some(first_line(&question.text, MARKER_LABEL_CHARS)).filter(|l| !l.is_empty());
                let q = MarkerQuestion { key: key.clone(), label: label.clone(), created_at: question.created_at.clone() };
                let (order, by_anchor) = groups.entry(slide).or_default();
                match by_anchor.get_mut(&anchor) {
                    Some(marker) => marker.questions.push(q),
                    None => {
                        order.push(anchor.clone());
                        by_anchor.insert(
                            anchor,
                            QuestionMarker {
                                key,
                                rect,
                                label,
                                created_at: q.created_at.clone(),
                                item_id: item.map(|it| it.id.clone()),
                                item_type: item.map(|it| it.kind.name()),
                                questions: vec![q],
                            },
                        );
                    }
                }
            }
        }
    }
    for (slide, (order, mut by_anchor)) in groups {
        let mut markers: Vec<QuestionMarker> = order
            .iter()
            .filter_map(|anchor| by_anchor.remove(anchor))
            .map(|mut m| {
                // Newest first (a stable sort: equal times keep their order, as Array.prototype.sort).
                m.questions.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                let newest = &m.questions[0];
                m.key = newest.key.clone();
                m.label = newest.label.clone();
                m.created_at = newest.created_at.clone();
                m
            })
            .collect();
        markers.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y).then(a.rect.x.total_cmp(&b.rect.x)));
        out.insert(slide, markers);
    }
    out
}

/// The number of questions asked with an item (the item menu's "이 필기로 물어본 질문 N개").
pub fn questions_on_item(markers: Option<&[QuestionMarker]>, item_id: &str) -> usize {
    markers.unwrap_or_default().iter().filter(|m| m.item_id.as_deref() == Some(item_id)).map(QuestionMarker::count).sum()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionLabelPlace {
    Left,
    Above,
    Inside,
}

/// The label's rough width in px: "Q" plus the count when there are several questions.
pub fn region_label_width(count: usize) -> f64 {
    if count > 1 { 20. + 7. * count.to_string().len() as f64 } else { 17. }
}

/// Bar (3 px) + its gap to the region (2 px) + the gap between the label and the bar (3 px).
const LABEL_OFFSET: f64 = 8.;
const LABEL_HEIGHT: f64 = 16.;

/// Where a region marker's "Q" label goes. The color bar runs just outside the region's left edge; the label sits
/// left of the bar at the region's top when there is room, else above the region's top-left corner, else inside it,
/// right of the bar (a region at the image's top-left corner). `layer_width` / `layer_height`: the image's size in px.
pub fn region_label_place(rect: &RegionRect, count: usize, layer_width: f64, layer_height: f64) -> RegionLabelPlace {
    if rect.x * layer_width >= LABEL_OFFSET + region_label_width(count) + 2. {
        RegionLabelPlace::Left
    } else if rect.y * layer_height >= LABEL_HEIGHT + 4. {
        RegionLabelPlace::Above
    } else {
        RegionLabelPlace::Inside
    }
}
