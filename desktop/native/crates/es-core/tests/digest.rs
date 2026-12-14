//! The 정리본 panel's state (es_core::digest), the cases of web/tests/digest-state.test.ts; the LLM choice
//! (es_core::providers, web/src/lib/providerChoice.ts).

use es_core::digest::{ContinueLabel, DigestView, Finished, NoteHint, StatusLabel, continue_label, digest_note, digest_view, finished, status_label};
use es_core::providers::{ProviderChoice, effective_choice, effort_name, provider_label};
use es_core::types::{DigestInfo, DigestSlide, EffortOption, ModelOption, ProviderInfo};

fn slides(n: u32, failed: &[u32]) -> Vec<DigestSlide> {
    (1..=n).map(|slide| DigestSlide { slide, title: format!("S{slide}"), markdown: "x".into(), failed: failed.contains(&slide) }).collect()
}

fn info() -> DigestInfo {
    DigestInfo {
        doc_id: "d".into(),
        status: "ready".into(),
        provider: None,
        model: None,
        effort: None,
        done: 4,
        total: 4,
        error: None,
        started_at: None,
        updated_at: None,
        slides: slides(4, &[]),
        summary: Some("summary".into()),
        markdown_path: "/lib/d/DIGEST.md".into(),
        usage: None,
    }
}

type Seen = (DigestView, Option<ContinueLabel>, Option<(String, Option<NoteHint>)>, StatusLabel);

fn view(i: &DigestInfo) -> Seen {
    let v = digest_view(i, i.total);
    (v, continue_label(i, &v), digest_note(i, &v), status_label(i, &v))
}

#[test]
fn a_finished_digest_offers_nothing_but_a_full_redo() {
    let (v, label, note, status) = view(&info());
    assert!(v.complete && !v.summary_pending);
    assert_eq!((label, note, status), (None, None, StatusLabel::Complete(4)));
}

#[test]
fn an_outdated_summary_offers_a_summary_only_run() {
    let error = "강의 요약을 만들지 못했습니다: rate limited";
    let (v, label, note, status) = view(&DigestInfo { summary: Some("summary of slides 1-3".into()), error: Some(error.into()), ..info() });
    assert!(v.complete && v.summary_pending && v.summary_outdated);
    assert_eq!(label, Some(ContinueLabel::RedoSummary));
    assert_eq!(note, Some((error.to_string(), Some(NoteHint::Outdated))));
    assert_eq!(status, StatusLabel::SummaryOutdated(4));
}

#[test]
fn no_summary_at_all() {
    let (v, label, note, status) = view(&DigestInfo { summary: None, error: Some("강의 요약을 만들지 못했습니다: timeout".into()), ..info() });
    assert!(v.summary_pending && !v.summary_outdated);
    assert_eq!(label, Some(ContinueLabel::MakeSummary));
    assert_eq!(note.unwrap().1, Some(NoteHint::Missing));
    assert_eq!(status, StatusLabel::NoSummary(4));
    assert_eq!(view(&DigestInfo { summary: None, ..info() }).1, Some(ContinueLabel::MakeSummary), "without a note either");
}

#[test]
fn failed_slides() {
    let error = "슬라이드 3의 정리본을 만들지 못했습니다 (이어서 만들기로 다시 시도할 수 있습니다)";
    let (v, label, note, status) = view(&DigestInfo { slides: slides(4, &[3]), error: Some(error.into()), ..info() });
    assert!(!v.complete && !v.summary_pending);
    assert_eq!((label, note, status), (Some(ContinueLabel::RetryFailed), Some((error.to_string(), None)), StatusLabel::Failed(1)));
}

#[test]
fn aborted_error_running() {
    let stopped = "사용자가 정리본 만들기를 중단했습니다";
    let (_, label, note, status) = view(&DigestInfo { status: "aborted".into(), done: 2, slides: slides(2, &[]), error: Some(stopped.into()), ..info() });
    assert_eq!((label, note, status), (Some(ContinueLabel::Continue), Some((stopped.to_string(), None)), StatusLabel::Aborted));
    assert_eq!(view(&DigestInfo { status: "aborted".into(), error: Some("중단".into()), ..info() }).1, Some(ContinueLabel::Continue), "aborted during the summary");
    let (_, label, note, status) = view(&DigestInfo { status: "error".into(), done: 0, slides: vec![], summary: None, error: Some("boom".into()), ..info() });
    assert_eq!((label, note, status), (Some(ContinueLabel::Continue), Some(("boom".to_string(), None)), StatusLabel::Error));
    let (_, label, note, status) = view(&DigestInfo { status: "running".into(), done: 1, error: Some("old note".into()), ..info() });
    assert_eq!((label, note, status), (None, None, StatusLabel::Running));
}

#[test]
fn what_a_finished_run_says_once() {
    assert_eq!(finished(Some("running"), &info()), Some(Finished::Done));
    assert_eq!(finished(Some("running"), &DigestInfo { slides: slides(4, &[2, 3]), ..info() }), Some(Finished::DoneWithFailures(2)));
    assert_eq!(finished(Some("running"), &DigestInfo { status: "error".into(), ..info() }), Some(Finished::Failed));
    assert_eq!(finished(Some("ready"), &info()), None);
    assert_eq!(finished(None, &info()), None);
    assert_eq!(finished(Some("running"), &DigestInfo { status: "running".into(), ..info() }), None);
}

fn provider(id: &str, available: bool) -> ProviderInfo {
    let effort = |id: &str| EffortOption { id: id.into(), label: format!("{id}!"), description: None };
    ProviderInfo {
        id: id.into(),
        label: format!("{id} label"),
        kind: "cli".into(),
        available,
        reason: None,
        version: None,
        models: vec![
            ModelOption { id: "big".into(), label: "Big".into(), description: None, efforts: Some(vec!["low".into(), "high".into()]) },
            ModelOption { id: "small".into(), label: "Small".into(), description: None, efforts: Some(vec!["low".into()]) },
        ],
        default_model: "big".into(),
        efforts: Some(vec![effort("low"), effort("high"), effort("odd")]),
    }
}

#[test]
fn the_choice_in_effect() {
    let providers = [provider("codex", false), provider("claude-code", true), provider("openai-api", true)];
    let choice = |p: &str, m: &str, e: &str| ProviderChoice { provider: p.into(), model: m.into(), effort: e.into() };
    assert_eq!(effective_choice(&providers, None), Some(choice("claude-code", "big", "")), "the first available");
    assert_eq!(effective_choice(&providers, Some(&choice("codex", "big", "high"))), Some(choice("claude-code", "big", "")), "unavailable");
    assert_eq!(effective_choice(&providers, Some(&choice("openai-api", "big", "high"))), Some(choice("openai-api", "big", "high")));
    assert_eq!(effective_choice(&providers, Some(&choice("openai-api", "small", "high"))), Some(choice("openai-api", "small", "")), "not for that model");
    assert_eq!(effective_choice(&providers, Some(&choice("openai-api", "typed", "odd"))), Some(choice("openai-api", "typed", "odd")), "typed by hand");
    assert_eq!(effective_choice(&[provider("codex", false)], None), None);
    assert_eq!(provider_label(&providers, "codex"), "codex label");
    assert_eq!(provider_label(&[], "anthropic-api"), "Claude API");
    assert_eq!(provider_label(&[], "agy"), "agy");
    let known = |e: &str| (e == "high").then_some("높음");
    assert_eq!(effort_name(&providers, "codex", "high", known), "높음");
    assert_eq!(effort_name(&providers, "codex", "odd", known), "odd!");
    assert_eq!(effort_name(&providers, "codex", "gone", known), "gone");
}
