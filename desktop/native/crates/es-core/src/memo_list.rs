//! The 메모 tab (DESIGN §25; web/src/lib/annotations/memoList.ts): the lecture's memos from the summary (no per-slide
//! loads), searched and filtered on the client. The texts are the app's (es_i18n): here only that a memo is blank.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::types::{MemoSummary, TagCount};

/// What the tab lists; the default lists every memo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoListFilter {
    /// Case-insensitive, over the text and the tags; whitespace-separated words must all match.
    pub query: String,
    /// Only memos carrying this tag (None = every tag).
    pub tag: Option<String>,
    /// Only memos of this slide (None = every slide).
    pub slide: Option<u32>,
}

/// JavaScript's `\s` and `trim` (as markdown.rs), so a query splits and a line trims as in the web client.
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// The memos matching the filter, in the summary's order (slide, then createdAt).
pub fn filter_memos<'a>(memos: &'a [MemoSummary], filter: &MemoListFilter) -> Vec<&'a MemoSummary> {
    let query = filter.query.to_lowercase();
    let terms: Vec<&str> = query.split(js_space).filter(|t| !t.is_empty()).collect();
    memos
        .iter()
        .filter(|m| {
            if filter.slide.is_some_and(|slide| m.slide != slide) || filter.tag.as_ref().is_some_and(|tag| !m.tags.contains(tag)) {
                return false;
            }
            if terms.is_empty() {
                return true;
            }
            let haystack = format!("{}\n{}", m.text, m.tags.join(" ")).to_lowercase();
            terms.iter().all(|t| haystack.contains(t))
        })
        .collect()
}

/// localeCompare for tags, near enough without ICU: case-insensitive, lower case first on a tie. Punctuation and
/// Hanja against Hangul still go by code point.
fn locale_order(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

/// The memos' tags with counts, most used first, then alphabetical (the filter chips).
pub fn memo_tag_counts(memos: &[MemoSummary]) -> Vec<TagCount> {
    let mut counts: HashMap<&str, u32> = HashMap::new();
    for tag in memos.iter().flat_map(|m| &m.tags) {
        *counts.entry(tag).or_default() += 1;
    }
    let mut out: Vec<TagCount> = counts.into_iter().map(|(tag, count)| TagCount { tag: tag.to_string(), count }).collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| locale_order(&a.tag, &b.tag)));
    out
}

/// The first two non-blank lines of a memo's summary text, trimmed. None for a blank memo (the tab says "(빈 메모)").
pub fn memo_lines(text: &str) -> Option<(&str, Option<&str>)> {
    let mut lines = text.split('\n').map(|l| l.trim_matches(js_space)).filter(|l| !l.is_empty());
    let first = lines.next()?;
    Some((first, lines.next()))
}
