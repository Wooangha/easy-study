//! Token usage and limits as the chat shows them (es_core::usage): the cases of web/tests/usage.test.ts. The texts
//! ("4.7만", "5시간 한도 12%") are es_i18n's; here the numbers and which line.

use es_core::js_date::{date_parse, iso_string};
use es_core::types::{ChatMessage, LimitStatus, LimitWindow, MessageKind, MessageRole, MessageStatus, SessionUsage, TokenUsage, UsageLimits};
use es_core::usage::{
    LatestLimits, LimitItem, LimitItemKind, LimitLevel, LimitsNote, LimitsTitle, LimitsTitleWindow, UsageHeading, UsageLine, UsageTitleLine, WindowLength,
    WindowName, add_session_usage, add_usage, current_windows, limit_items, limits_age, limits_title, newer_limits, next_limits_change, read_latest_limits,
    read_usage_limits, session_usage_summary, unrecorded_answers, usage_bar, usage_bar_redraw_at, usage_line, usage_title, window_name, with_latest_limits,
};
use serde_json::json;

const HOUR: f64 = 3_600_000.;

fn now() -> f64 {
    date_parse("2026-09-29T03:00:00.000Z")
}

fn later(hours: f64) -> String {
    iso_string(now() + hours * HOUR).unwrap()
}

fn usage(input: u64, output: u64) -> TokenUsage {
    TokenUsage { input, output, ..TokenUsage::default() }
}

// ---------------------------------------------------------------------------
// Token counts
// ---------------------------------------------------------------------------

#[test]
fn usage_line_the_cached_part_only_when_there_is_one() {
    let u = TokenUsage { input: 47_213, cached_input: Some(41_000), output: 820, reasoning: Some(120), ..TokenUsage::default() };
    assert_eq!(usage_line(&u), UsageLine { input: 47_213, cached: Some(41_000), output: 820 });
    assert_eq!(usage_line(&usage(8_595, 5)), UsageLine { input: 8_595, cached: None, output: 5 });
    assert_eq!(usage_line(&TokenUsage { cached_input: Some(0), ..usage(1, 1) }).cached, None);
}

#[test]
fn usage_title_the_exact_numbers_parts_indented_then_the_total() {
    use UsageTitleLine::*;
    let u = TokenUsage { input: 42_506, cached_input: Some(41_000), cache_write: Some(1_500), output: 820, reasoning: Some(300) };
    assert_eq!(
        usage_title(&u, UsageHeading::Answer),
        [Heading(UsageHeading::Answer), Input(42_506), CacheRead(41_000), CacheWrite(1_500), Output(820), Reasoning(300), Total(43_326)]
    );
    assert_eq!(usage_title(&usage(10, 2), UsageHeading::Session), [Heading(UsageHeading::Session), Input(10), Output(2), Total(12)]);
}

#[test]
fn session_usage_summary_the_sessions_total_the_priming_part_in_the_tooltip() {
    let summary = session_usage_summary(
        &SessionUsage { total: TokenUsage { input: 120_000, cached_input: Some(80_000), output: 3_000, ..TokenUsage::default() }, priming: Some(usage(40_000, 900)) },
        0,
    );
    assert_eq!(summary.total, 123_000);
    assert_eq!(summary.title[0], UsageTitleLine::Heading(UsageHeading::Session));
    assert!(summary.title.contains(&UsageTitleLine::Total(123_000)));
    assert_eq!(summary.title.last(), Some(&UsageTitleLine::SessionPriming(40_900)));
    let plain = session_usage_summary(&SessionUsage { total: usage(5, 1), priming: None }, 0);
    assert!(!plain.title.iter().any(|l| matches!(l, UsageTitleLine::SessionPriming(_))));
}

#[test]
fn answers_saved_before_usage_was_recorded_are_named_as_left_out_of_the_total() {
    let answer = |status: MessageStatus, usage: Option<TokenUsage>| ChatMessage {
        id: "x".into(),
        role: MessageRole::Assistant,
        text: String::new(),
        slide: 1,
        removed_from: None,
        kind: MessageKind::Question,
        created_at: "2026-09-26T00:00:00.000Z".into(),
        status,
        error: None,
        context: None,
        attachments: Vec::new(),
        provider: None,
        model: None,
        effort: None,
        duration_ms: None,
        usage,
    };
    let messages = [
        answer(MessageStatus::Complete, None), // the old priming
        ChatMessage { role: MessageRole::User, ..answer(MessageStatus::Complete, None) },
        answer(MessageStatus::Complete, None), // an old answer
        answer(MessageStatus::Error, None),
        answer(MessageStatus::Complete, Some(usage(50_000, 900))),
        answer(MessageStatus::Streaming, None),
    ];
    assert_eq!(unrecorded_answers(&messages), 2);
    let summary = session_usage_summary(&SessionUsage { total: usage(50_000, 900), priming: None }, 2);
    assert_eq!(summary.title.last(), Some(&UsageTitleLine::Unrecorded(2)));
    let none = session_usage_summary(&SessionUsage { total: usage(1, 1), priming: None }, 0);
    assert!(!none.title.iter().any(|l| matches!(l, UsageTitleLine::Unrecorded(_))));
}

#[test]
fn a_turn_adds_up_count_by_count() {
    let a = TokenUsage { input: 10, cached_input: Some(4), cache_write: None, output: 2, reasoning: Some(1) };
    let b = TokenUsage { input: 5, cached_input: None, cache_write: Some(3), output: 1, reasoning: None };
    assert_eq!(add_usage(Some(&a), Some(&b)), Some(TokenUsage { input: 15, cached_input: Some(4), cache_write: Some(3), output: 3, reasoning: Some(1) }));
    assert_eq!(add_usage(None, Some(&b)), Some(b));
    assert_eq!(add_usage(None, None), None);
    assert_eq!(add_usage(Some(&TokenUsage { cached_input: Some(0), ..a }), Some(&b)).unwrap().cached_input, None, "a part only above zero");
    let session = SessionUsage { total: usage(100, 10), priming: Some(usage(80, 5)) };
    assert_eq!(add_session_usage(Some(&session), Some(&usage(1, 1)), false), Some(SessionUsage { total: usage(101, 11), priming: Some(usage(80, 5)) }));
    assert_eq!(add_session_usage(Some(&session), Some(&usage(1, 1)), true), Some(SessionUsage { total: usage(101, 11), priming: Some(usage(81, 6)) }));
    assert_eq!(add_session_usage(None, Some(&usage(1, 1)), true), Some(SessionUsage { total: usage(1, 1), priming: Some(usage(1, 1)) }));
    assert_eq!(add_session_usage(None, Some(&usage(1, 1)), false), Some(SessionUsage { total: usage(1, 1), priming: None }));
    assert_eq!(add_session_usage(Some(&session), None, true), Some(session));
}

// ---------------------------------------------------------------------------
// Usage limits
// ---------------------------------------------------------------------------

fn window(minutes: u32, used_percent: f64) -> LimitWindow {
    LimitWindow { minutes, used_percent, resets_at: None, label: None, binding: false }
}

fn resets(w: LimitWindow, hours: f64) -> LimitWindow {
    LimitWindow { resets_at: Some(later(hours)), ..w }
}

fn limits_at(windows: Vec<LimitWindow>, status: LimitStatus, at: f64) -> UsageLimits {
    UsageLimits { at: iso_string(at).unwrap(), status, windows }
}

fn limits(windows: Vec<LimitWindow>, status: LimitStatus) -> UsageLimits {
    limits_at(windows, status, now() - 60_000.)
}

/// Each item as (index, first, percent, resets_at) or the standalone status, with its level.
fn items(l: Option<&UsageLimits>, at: f64) -> Vec<(String, LimitLevel)> {
    limit_items(l, at)
        .into_iter()
        .map(|LimitItem { kind, level }| {
            let text = match kind {
                LimitItemKind::Window { index, first, percent, resets_at, .. } => format!("{index}{} {percent}%{}", if first { " 한도" } else { "" }, resets_at.map_or(String::new(), |t| format!(" ({t})"))),
                LimitItemKind::Reached => "도달".into(),
                LimitItemKind::Near => "임박".into(),
            };
            (text, level)
        })
        .collect()
}

#[test]
fn window_name_by_length_a_model_family_keeps_its_name() {
    let name = |minutes: u32, label: Option<&str>| window_name(&LimitWindow { label: label.map(str::to_string), ..window(minutes, 0.) }).length;
    assert_eq!(name(300, None), WindowLength::Hours(5));
    assert_eq!(name(10_080, None), WindowLength::Weekly);
    assert_eq!(window_name(&LimitWindow { label: Some("Opus".into()), ..window(10_080, 0.) }), WindowName { length: WindowLength::Weekly, label: Some("Opus") });
    assert_eq!(window_name(&LimitWindow { label: Some(String::new()), ..window(10_080, 0.) }).label, None);
    assert_eq!(name(4_320, None), WindowLength::Days(3));
    assert_eq!(name(90, None), WindowLength::Minutes(90));
}

#[test]
fn limit_items_warning_from_80_percent_over_the_limit_at_100() {
    let plus = limits(vec![resets(window(300, 12.4), 2.), resets(window(10_080, 9.), 90.)], LimitStatus::Ok);
    assert_eq!(items(Some(&plus), now()), [("0 한도 12%".to_string(), LimitLevel::Ok), ("1 9%".to_string(), LimitLevel::Ok)]);
    let levels: Vec<LimitLevel> =
        limit_items(Some(&limits(vec![resets(window(300, 85.), 1.), resets(window(10_080, 101.), 9.)], LimitStatus::Ok)), now()).iter().map(|i| i.level).collect();
    assert_eq!(levels, [LimitLevel::Warn, LimitLevel::Danger]);
    assert!(limit_items(None, now()).is_empty());
}

#[test]
fn a_window_whose_reset_time_has_passed_is_left_out_without_a_reset_time_it_lasts_its_length() {
    let old = limits(vec![resets(window(300, 95.), -1.), resets(window(10_080, 40.), 24.), LimitWindow { label: Some("Spark".into()), ..window(300, 50.) }], LimitStatus::Ok);
    assert_eq!(current_windows(&old, now()), [1, 2]);
    assert_eq!(current_windows(&old, now() + 6. * HOUR), [1]);
    assert!(limit_items(Some(&limits(vec![resets(window(300, 99.), -0.1)], LimitStatus::Ok)), now()).is_empty(), "nothing current: no line");
}

#[test]
fn the_providers_warning_reached_status_marks_the_window_it_is_about_or_stands_alone() {
    let warned = limits(vec![resets(window(300, 40.), 2.), LimitWindow { label: Some("Opus".into()), ..resets(window(10_080, 70.), 50.) }], LimitStatus::Warning);
    assert_eq!(items(Some(&warned), now()), [("0 한도 40%".to_string(), LimitLevel::Ok), (format!("1 70% ({})", later(50.)), LimitLevel::Warn)]);
    // Claude names the window (rateLimitType): not the fullest one.
    let named = limits(vec![resets(window(300, 78.), 2.), LimitWindow { binding: true, ..resets(window(10_080, 75.), 50.) }], LimitStatus::Warning);
    assert_eq!(limit_items(Some(&named), now()).iter().map(|i| i.level).collect::<Vec<_>>(), [LimitLevel::Ok, LimitLevel::Warn]);
    assert_eq!(items(Some(&limits(vec![], LimitStatus::Reached)), now()), [("도달".to_string(), LimitLevel::Danger)]);
    assert_eq!(items(Some(&limits(vec![], LimitStatus::Warning)), now()), [("임박".to_string(), LimitLevel::Warn)]);
    // A day-old status says nothing about now.
    assert!(limit_items(Some(&limits_at(vec![], LimitStatus::Reached, now() - 30. * HOUR)), now()).is_empty());
}

#[test]
fn reached_then_the_window_it_is_about_resets_the_status_is_gone_with_it() {
    // Claude refused at 01:00: the 5-hour window at 100 % (resets 03:00 + 1 h), the week at 40 %.
    let at = now() - 2. * HOUR;
    let reached = limits_at(vec![LimitWindow { binding: true, ..resets(window(300, 100.), 1.) }, resets(window(10_080, 40.), 90.)], LimitStatus::Reached, at);
    assert_eq!(items(Some(&reached), now()), [(format!("0 한도 100% ({})", later(1.)), LimitLevel::Danger), ("1 40%".to_string(), LimitLevel::Ok)]);
    assert_eq!(limits_title(&reached, now()).note, Some(LimitsNote::Reached));
    // After the reset the week is fine: not shown as used up.
    assert_eq!(items(Some(&reached), now() + 2. * HOUR), [("1 한도 40%".to_string(), LimitLevel::Ok)]);
    assert_eq!(limits_title(&reached, now() + 2. * HOUR).note, None);
    // Codex names no window: its fullest one, gone at its reset too (no standalone 사용 한도 도달).
    let codex = limits_at(vec![resets(window(300, 100.), -1.)], LimitStatus::Reached, at);
    assert!(limit_items(Some(&codex), now()).is_empty());
    // A warning moves to no other window either.
    let warned = limits_at(vec![LimitWindow { binding: true, ..resets(window(300, 90.), -0.5) }, resets(window(10_080, 30.), 90.)], LimitStatus::Warning, at);
    assert_eq!(items(Some(&warned), now()), [("1 한도 30%".to_string(), LimitLevel::Ok)]);
}

#[test]
fn an_older_report_says_when_it_was_made_the_line_changes_by_itself_at_the_next_reset() {
    let fresh = limits(vec![resets(window(300, 12.), 2.)], LimitStatus::Ok);
    assert_eq!(limits_age(&fresh, now()), None);
    let old = limits_at(vec![resets(window(10_080, 12.), 20.)], LimitStatus::Ok, now() - 3. * HOUR);
    assert_eq!(limits_age(&old, now()), Some(old.at.as_str()));

    // The age label at an hour, then the 5-hour reset.
    assert_eq!(next_limits_change(&fresh, now()), Some(date_parse(&fresh.at) + HOUR));
    assert_eq!(next_limits_change(&fresh, date_parse(&fresh.at) + HOUR), Some(date_parse(&later(2.))));
    // A window without a reset time lasts its length after the report.
    let no_reset = limits_at(vec![window(90, 5.)], LimitStatus::Ok, now() - 2. * HOUR);
    assert_eq!(next_limits_change(&no_reset, now()), Some(date_parse(&no_reset.at) + 24. * HOUR));
    assert_eq!(next_limits_change(&limits_at(vec![], LimitStatus::Ok, now() - 48. * HOUR), now()), None);
}

#[test]
fn limits_are_the_accounts_the_newest_report_of_each_provider_wins_whichever_session_it_came_from() {
    let older = limits_at(vec![window(300, 85.)], LimitStatus::Ok, now() - 2. * HOUR);
    let newer = limits_at(vec![window(300, 12.)], LimitStatus::Ok, now() - HOUR);
    assert_eq!(newer_limits(Some(&older), Some(&newer)), Some(&newer));
    assert_eq!(newer_limits(Some(&newer), Some(&older)), Some(&newer));
    assert_eq!(newer_limits(None, Some(&older)), Some(&older));
    assert_eq!(newer_limits(None, None), None);
    let bad = UsageLimits { at: "x".into(), ..newer.clone() };
    assert!(std::ptr::eq(newer_limits(Some(&bad), Some(&newer)).unwrap(), &bad), "an unreadable time keeps the first");

    let mut latest = LatestLimits::new();
    assert!(with_latest_limits(&mut latest, "claude-code", Some(&newer)));
    assert_eq!(latest, LatestLimits::from([("claude-code".to_string(), newer.clone())]));
    assert!(!with_latest_limits(&mut latest, "claude-code", Some(&older)), "an older session does not replace it");
    assert!(!with_latest_limits(&mut latest, "claude-code", Some(&newer)), "the same report");
    assert!(!with_latest_limits(&mut latest, "claude-code", None));
    assert!(with_latest_limits(&mut latest, "codex", Some(&older)));
    assert_eq!(latest.len(), 2);

    let stored = json!({ "claude-code": serde_json::to_value(&newer).unwrap(), "codex": { "at": "x" } });
    assert_eq!(read_latest_limits(&stored), LatestLimits::from([("claude-code".to_string(), newer.clone())]));
    assert!(read_latest_limits(&json!(null)).is_empty());
    assert!(read_latest_limits(&json!("junk")).is_empty());
    assert_eq!(read_usage_limits(&serde_json::to_value(&newer).unwrap()), Some(newer));
}

#[test]
fn limits_title_provider_report_time_each_window_with_its_reset_time() {
    let plus = limits(vec![resets(window(300, 12.), 2.), window(10_080, 9.)], LimitStatus::Ok);
    let reset = later(2.);
    assert_eq!(
        limits_title(&plus, now()),
        LimitsTitle {
            at: &plus.at,
            windows: vec![
                LimitsTitleWindow { index: 0, name: WindowName { length: WindowLength::Hours(5), label: None }, percent: 12, resets_at: Some(&reset) },
                LimitsTitleWindow { index: 1, name: WindowName { length: WindowLength::Weekly, label: None }, percent: 9, resets_at: None },
            ],
            note: None,
        }
    );
    assert_eq!(limits_title(&limits(vec![], LimitStatus::Reached), now()).note, Some(LimitsNote::Reached));
    assert_eq!(limits_title(&limits(vec![], LimitStatus::Warning), now()).note, Some(LimitsNote::Near));
}

#[test]
fn the_usage_bar_under_the_composer() {
    assert_eq!(usage_bar(None, None, false, None, now()), None, "nothing known: no bar");
    let live = usage(10, 2);
    let bar = usage_bar(None, Some(&live), true, None, now()).unwrap();
    assert_eq!(bar.total, Some(SessionUsage { total: live, priming: Some(live) }));
    assert!(bar.items.is_empty() && bar.age.is_none());
    let old = limits_at(vec![resets(window(10_080, 12.), 20.)], LimitStatus::Ok, now() - 3. * HOUR);
    let bar = usage_bar(None, None, false, Some(&old), now()).unwrap();
    assert_eq!((bar.total, bar.items.len(), bar.age), (None, 1, Some(old.at.as_str())));
    // Nothing current: no age either.
    let gone = limits_at(vec![resets(window(300, 12.), -1.)], LimitStatus::Ok, now() - 3. * HOUR);
    assert_eq!(usage_bar(None, None, false, Some(&gone), now()), None);
    // Redrawn a second after the line changes by itself.
    assert_eq!(usage_bar_redraw_at(Some(&old), now()), Some(date_parse(&later(20.)) + 1000.));
    assert_eq!(usage_bar_redraw_at(None, now()), None);
}
