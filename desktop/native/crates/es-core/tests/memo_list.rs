//! The 메모 tab (es_core::memo_list), the cases of web/tests/memo-list.test.ts: search over text and tags, the tag and
//! slide filters, tag counts, the two lines.

use es_core::memo_list::{MemoListFilter, filter_memos, memo_lines, memo_tag_counts};
use es_core::types::{AnnotationColor, MemoSummary, TagCount};

fn memo(id: &str, slide: u32, text: &str, tags: &[&str]) -> MemoSummary {
    MemoSummary {
        id: id.into(),
        slide,
        color: AnnotationColor::Yellow,
        text: text.into(),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        tutor: true,
        created_at: "2026-09-29T10:00:00.000Z".into(),
        updated_at: "2026-09-29T10:00:00.000Z".into(),
        recorded_at: None,
        links: vec![],
    }
}

fn memos() -> Vec<MemoSummary> {
    vec![
        memo("an-000000000001", 2, "LL(1) 파싱 테이블\n첫째 줄 아래", &["시험", "파싱"]),
        memo("an-000000000002", 2, "예제 다시 풀기", &["예제"]),
        memo("an-000000000003", 5, "Follow 집합 계산", &["시험"]),
        memo("an-000000000004", 9, "", &[]),
    ]
}

fn query(q: &str) -> MemoListFilter {
    MemoListFilter { query: q.into(), ..Default::default() }
}

fn ids(list: &[&MemoSummary]) -> Vec<String> {
    list.iter().map(|m| m.id.clone()).collect()
}

fn slides(list: &[&MemoSummary]) -> Vec<u32> {
    list.iter().map(|m| m.slide).collect()
}

fn tag_count(tag: &str, count: u32) -> TagCount {
    TagCount { tag: tag.into(), count }
}

#[test]
fn no_filter_everything_in_order() {
    let memos = memos();
    assert_eq!(ids(&filter_memos(&memos, &MemoListFilter::default())), memos.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
}

#[test]
fn search_words_must_all_match_in_the_text_or_the_tags_case_insensitively() {
    let memos = memos();
    assert_eq!(slides(&filter_memos(&memos, &query("파싱"))), [2]);
    assert_eq!(slides(&filter_memos(&memos, &query("follow"))), [5]);
    assert_eq!(ids(&filter_memos(&memos, &query("시험"))), ["an-000000000001", "an-000000000003"]);
    assert_eq!(ids(&filter_memos(&memos, &query("시험 집합"))), ["an-000000000003"]);
    assert_eq!(filter_memos(&memos, &query("   ")), memos.iter().collect::<Vec<_>>());
}

#[test]
fn tag_and_slide_filters_combine_with_the_search() {
    let memos = memos();
    let tag = |t: &str| Some(t.to_string());
    assert_eq!(slides(&filter_memos(&memos, &MemoListFilter { tag: tag("시험"), ..Default::default() })), [2, 5]);
    assert_eq!(filter_memos(&memos, &MemoListFilter { slide: Some(2), ..Default::default() }).len(), 2);
    assert!(filter_memos(&memos, &MemoListFilter { query: "예제".into(), tag: tag("시험"), slide: None }).is_empty());
    assert_eq!(ids(&filter_memos(&memos, &MemoListFilter { query: String::new(), tag: tag("시험"), slide: Some(5) })), ["an-000000000003"]);
}

#[test]
fn tags_most_used_first_then_alphabetical() {
    assert_eq!(memo_tag_counts(&memos()), [tag_count("시험", 2), tag_count("예제", 1), tag_count("파싱", 1)]);
    assert!(memo_tag_counts(&[]).is_empty());
    // localeCompare: case does not split the alphabet, lower case first on a tie.
    let mixed = [memo("an-000000000005", 1, "", &["Exam", "algorithm", "exam", "Basics"])];
    assert_eq!(memo_tag_counts(&mixed), [tag_count("algorithm", 1), tag_count("Basics", 1), tag_count("exam", 1), tag_count("Exam", 1)]);
}

#[test]
fn the_first_two_non_blank_lines_a_blank_memo_says_so() {
    assert_eq!(memo_lines("LL(1) 파싱 테이블\n\n첫째 줄 아래\n셋째"), Some(("LL(1) 파싱 테이블", Some("첫째 줄 아래"))));
    assert_eq!(memo_lines("한 줄"), Some(("한 줄", None)));
    // "(빈 메모)" is the app's text (es_i18n).
    assert_eq!(memo_lines("  \n "), None);
}
