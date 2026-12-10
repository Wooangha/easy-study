//! Undo / redo of slide annotations (DESIGN §25; web/src/lib/annotations/history.ts): one stack per document in edit
//! order. Each entry holds the inverse ops of a mutation, computed from the document before it, and the ops to redo
//! it. A group action is one entry. Consecutive edits of one item's text (or size) within TEXT_COALESCE_MS are one
//! entry. At most MAX_HISTORY entries.

use std::collections::HashSet;

use serde_json::Value;

use crate::annotations::apply_ops;
use crate::types::{AnnotationOp, ItemPatch, SlideAnnotations};

pub const MAX_HISTORY: usize = 50;
/// Text (or size) edits of the same item closer than this are coalesced (ms).
pub const TEXT_COALESCE_MS: u64 = 2000;
const COALESCED_FIELDS: [&str; 2] = ["text", "size"];

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub slide: u32,
    pub undo: Vec<AnnotationOp>,
    pub redo: Vec<AnnotationOp>,
    /// When it was recorded (ms; coalescing).
    pub at: u64,
    /// `id/field` when the entry edits only that one field of that one item.
    pub field_of: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
}

/// The inverse of one op on `doc` (None when the op changes nothing there).
fn inverse_of(doc: &SlideAnnotations, op: &AnnotationOp) -> Option<AnnotationOp> {
    match op {
        AnnotationOp::Add { item } => (!doc.items.iter().any(|it| it.id == item.id)).then(|| AnnotationOp::Remove { id: item.id.clone() }),
        AnnotationOp::Update { id, patch } => {
            let item = doc.items.iter().find(|it| &it.id == id)?;
            let Ok(Value::Object(record)) = serde_json::to_value(item) else { return None };
            let mut previous = ItemPatch::new();
            for key in patch.keys() {
                if key == "updatedAt" {
                    continue;
                }
                // A field the item did not have (a text box's first size): the inverse removes it again (null).
                previous.insert(key.clone(), record.get(key).cloned().unwrap_or(Value::Null));
            }
            (!previous.is_empty()).then(|| AnnotationOp::Update { id: id.clone(), patch: previous })
        }
        AnnotationOp::Remove { id } => doc.items.iter().find(|it| &it.id == id).map(|item| AnnotationOp::Add { item: item.clone() }),
        AnnotationOp::HideMarker { key } => (!doc.hidden_markers.contains(key)).then(|| AnnotationOp::UnhideMarker { key: key.clone() }),
        AnnotationOp::UnhideMarker { key } => doc.hidden_markers.contains(key).then(|| AnnotationOp::HideMarker { key: key.clone() }),
    }
}

/// The ops that undo `ops` applied on `doc`, in the order to apply them (the last op is undone first), except that a
/// run of re-adds keeps the items' original order (undoing a group delete puts them back in their z-order).
pub fn inverse_ops(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> Vec<AnnotationOp> {
    let mut out: Vec<AnnotationOp> = Vec::new();
    let mut current = doc.clone();
    for op in ops {
        if let Some(inverse) = inverse_of(&current, op) {
            out.insert(0, inverse);
        }
        apply_ops(&mut current, std::slice::from_ref(op));
    }
    let mut i = 0;
    while i < out.len() {
        if !matches!(out[i], AnnotationOp::Add { .. }) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < out.len() && matches!(out[j], AnnotationOp::Add { .. }) {
            j += 1;
        }
        out[i..j].reverse();
        i = j;
    }
    out
}

/// `id/field` when these ops change only one coalescing field of one item.
fn field_edit_of(ops: &[AnnotationOp]) -> Option<String> {
    let [AnnotationOp::Update { id, patch }] = ops else { return None };
    let keys: Vec<&String> = patch.keys().filter(|k| *k != "updatedAt").collect();
    match keys[..] {
        [key] if COALESCED_FIELDS.contains(&key.as_str()) => Some(format!("{id}/{key}")),
        _ => None,
    }
}

impl History {
    /// Records a mutation (`ops` about to be applied on `doc`, the document before it) at `now`; clears the redo
    /// stack. Nothing is recorded when the ops change nothing. A text (or size) edit of the item and field the
    /// previous entry edited (within TEXT_COALESCE_MS) merges into it.
    pub fn record(&mut self, slide: u32, doc: &SlideAnnotations, ops: &[AnnotationOp], now: u64) {
        let undo = inverse_ops(doc, ops);
        if undo.is_empty() {
            return;
        }
        let field_of = field_edit_of(ops);
        if let (Some(field), Some(last)) = (&field_of, self.undo.last_mut())
            && last.slide == slide
            && last.field_of.as_ref() == Some(field)
            && now.saturating_sub(last.at) <= TEXT_COALESCE_MS
        {
            last.redo = ops.to_vec();
            last.at = now;
            self.redo.clear();
            return;
        }
        self.undo.push(HistoryEntry { slide, undo, redo: ops.to_vec(), at: now, field_of });
        if self.undo.len() > MAX_HISTORY {
            let extra = self.undo.len() - MAX_HISTORY;
            self.undo.drain(..extra);
        }
        self.redo.clear();
    }

    /// Takes the most recent entry off the undo stack (onto the redo stack).
    pub fn pop_undo(&mut self) -> Option<HistoryEntry> {
        let entry = self.undo.pop()?;
        self.redo.push(entry.clone());
        Some(entry)
    }

    /// Takes the most recent entry off the redo stack (back onto the undo stack).
    pub fn pop_redo(&mut self) -> Option<HistoryEntry> {
        let entry = self.redo.pop()?;
        self.undo.push(entry.clone());
        Some(entry)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Without the entries of `slide` that only added some of `ids` (the server refused those adds).
    pub fn drop_adds(&mut self, slide: u32, ids: &HashSet<String>) {
        let keep = |e: &HistoryEntry| e.slide != slide || !e.redo.iter().all(|op| matches!(op, AnnotationOp::Add { item } if ids.contains(&item.id)));
        self.undo.retain(keep);
        self.redo.retain(keep);
    }

    /// Without the entries of `slide` (its document was replaced by another device's).
    pub fn prune_slide(&mut self, slide: u32) {
        self.undo.retain(|e| e.slide != slide);
        self.redo.retain(|e| e.slide != slide);
    }
}

/// The item an entry is about (to flash it after an undo), if one.
pub fn entry_item_id(entry: &HistoryEntry) -> Option<&str> {
    entry.undo.iter().find_map(|op| match op {
        AnnotationOp::Add { item } => Some(item.id.as_str()),
        AnnotationOp::Update { id, .. } | AnnotationOp::Remove { id } => Some(id.as_str()),
        _ => None,
    })
}
