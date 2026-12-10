//! Token usage and subscription limits in the chat (DESIGN §23; web/src/lib/usage.ts, shared/usage.ts and the pure
//! parts of UsageBar.tsx): a session's totals with the streaming turn added, the exact numbers for tooltips, and the
//! limit windows with a warning level. Limits are the account's, not a session's: the newest report of each provider
//! is shown, whichever session it came from. The texts are the app's (es_i18n tokens / count and chat.usage): here
//! only the numbers and which line.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::ink::js_round;
use crate::js_date::date_parse;
use crate::types::{ChatMessage, LimitStatus, LimitWindow, MessageRole, MessageStatus, SessionUsage, TokenUsage, UsageLimits};

/// From this share of a window on, it is shown as a warning.
pub const LIMIT_WARN_PERCENT: f64 = 80.;
/// A limits report this old shows when it was made ("14:30 기준"): the account may have been used elsewhere since.
pub const LIMITS_AGED_MS: f64 = 60. * 60_000.;
/// A 'warning' / 'reached' status without any window counts this long after its report.
pub const STATUS_ONLY_MS: f64 = 24. * 60. * 60_000.;

// ---------------------------------------------------------------------------
// Token counts
// ---------------------------------------------------------------------------

fn positive(n: u64) -> Option<u64> {
    (n > 0).then_some(n)
}

/// a + b, count by count (the optional parts kept only above zero); None when both are.
pub fn add_usage(a: Option<&TokenUsage>, b: Option<&TokenUsage>) -> Option<TokenUsage> {
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) => (a, b),
        (only, None) | (None, only) => return only.copied(),
    };
    let part = |x: Option<u64>, y: Option<u64>| positive(x.unwrap_or(0) + y.unwrap_or(0));
    Some(TokenUsage {
        input: a.input + b.input,
        cached_input: part(a.cached_input, b.cached_input),
        cache_write: part(a.cache_write, b.cache_write),
        output: a.output + b.output,
        reasoning: part(a.reasoning, b.reasoning),
    })
}

/// The session's totals after a turn that used `usage` (a priming turn also counts as priming).
pub fn add_session_usage(session: Option<&SessionUsage>, usage: Option<&TokenUsage>, priming: bool) -> Option<SessionUsage> {
    let Some(usage) = usage else { return session.copied() };
    let total = add_usage(session.map(|s| &s.total), Some(usage)).unwrap_or(*usage);
    let earlier = session.and_then(|s| s.priming.as_ref());
    Some(SessionUsage { total, priming: if priming { add_usage(earlier, Some(usage)) } else { earlier.copied() } })
}

/// The muted line under an answer: "입력 4.7만 (캐시 4.1만) · 출력 820" (chat.usage.line with es_i18n tokens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsageLine {
    pub input: u64,
    /// Shown only when some input came from the cache.
    pub cached: Option<u64>,
    pub output: u64,
}

pub fn usage_line(usage: &TokenUsage) -> UsageLine {
    UsageLine { input: usage.input, cached: usage.cached_input.and_then(positive), output: usage.output }
}

/// The heading of a usage tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageHeading {
    /// 이 답변에 쓴 토큰.
    Answer,
    /// 이 대화에서 쓴 토큰 (…).
    Session,
}

/// One line of a usage tooltip (exact counts, es_i18n count; the parts of input / output indented).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageTitleLine {
    Heading(UsageHeading),
    Input(u64),
    CacheRead(u64),
    CacheWrite(u64),
    Output(u64),
    Reasoning(u64),
    Total(u64),
    /// 그중 슬라이드 전달 N.
    SessionPriming(u64),
    /// 토큰이 기록되지 않은 답변 N개는 빠져 있어요.
    Unrecorded(usize),
}

/// The exact numbers (tooltip), one per line, headed by `heading`.
pub fn usage_title(usage: &TokenUsage, heading: UsageHeading) -> Vec<UsageTitleLine> {
    let mut lines = vec![UsageTitleLine::Heading(heading), UsageTitleLine::Input(usage.input)];
    lines.extend(usage.cached_input.and_then(positive).map(UsageTitleLine::CacheRead));
    lines.extend(usage.cache_write.and_then(positive).map(UsageTitleLine::CacheWrite));
    lines.push(UsageTitleLine::Output(usage.output));
    lines.extend(usage.reasoning.and_then(positive).map(UsageTitleLine::Reasoning));
    lines.push(UsageTitleLine::Total(usage.total()));
    lines
}

/// Answers of a session whose tokens are not in its totals: saved before usage was recorded (or not reported by the
/// provider).
pub fn unrecorded_answers(messages: &[ChatMessage]) -> usize {
    messages.iter().filter(|m| m.role == MessageRole::Assistant && m.status == MessageStatus::Complete && m.usage.is_none()).count()
}

/// The session's total ("이 대화 12.3만 토큰") and its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUsageSummary {
    pub total: u64,
    pub title: Vec<UsageTitleLine>,
}

/// The session's total and its tooltip, which names the answers left out (`unrecorded`).
pub fn session_usage_summary(usage: &SessionUsage, unrecorded: usize) -> SessionUsageSummary {
    let mut title = usage_title(&usage.total, UsageHeading::Session);
    title.extend(usage.priming.as_ref().map(|p| UsageTitleLine::SessionPriming(p.total())));
    if unrecorded > 0 {
        title.push(UsageTitleLine::Unrecorded(unrecorded));
    }
    SessionUsageSummary { total: usage.total.total(), title }
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// A limit window's length as named: "5시간", "주간", "3일", "90분".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowLength {
    Weekly,
    Days(u32),
    Hours(u32),
    Minutes(u32),
}

/// A window's name; a model family's own limit gets its label: "주간(Opus)" (chat.usage.windowOf).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowName<'a> {
    pub length: WindowLength,
    pub label: Option<&'a str>,
}

pub fn window_name(window: &LimitWindow) -> WindowName<'_> {
    let m = window.minutes;
    let length = if m == 7 * 24 * 60 {
        WindowLength::Weekly
    } else if m.is_multiple_of(24 * 60) {
        WindowLength::Days(m / (24 * 60))
    } else if m.is_multiple_of(60) {
        WindowLength::Hours(m / 60)
    } else {
        WindowLength::Minutes(m)
    };
    WindowName { length, label: window.label.as_deref().filter(|l| !l.is_empty()) }
}

fn resets_ms(window: &LimitWindow) -> f64 {
    window.resets_at.as_deref().map_or(f64::NAN, date_parse)
}

/// The windows (indices) that still say something at `now` (ms): one whose reset time has passed started over (its
/// share is gone), and one without a reset time counts only for its own length after the report.
pub fn current_windows(limits: &UsageLimits, now: f64) -> Vec<usize> {
    let reported_at = date_parse(&limits.at);
    let current = |w: &LimitWindow| {
        if !w.used_percent.is_finite() || w.minutes == 0 {
            return false;
        }
        let resets = resets_ms(w);
        if !resets.is_nan() {
            return resets > now;
        }
        reported_at.is_finite() && reported_at + f64::from(w.minutes) * 60_000. > now
    };
    limits.windows.iter().enumerate().filter(|(_, w)| current(w)).map(|(i, _)| i).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LimitLevel {
    Ok,
    Warn,
    Danger,
}

fn level_of(percent: f64) -> LimitLevel {
    if percent >= 100. {
        LimitLevel::Danger
    } else if percent >= LIMIT_WARN_PERCENT {
        LimitLevel::Warn
    } else {
        LimitLevel::Ok
    }
}

/// The window (index) a warning / reached status is about: the one the provider named, else the fullest one.
fn status_window(limits: &UsageLimits) -> Option<usize> {
    if let Some(i) = limits.windows.iter().position(|w| w.binding) {
        return Some(i);
    }
    let mut fullest: Option<usize> = None;
    for (i, w) in limits.windows.iter().enumerate() {
        if fullest.is_none_or(|f| w.used_percent > limits.windows[f].used_percent) {
            fullest = Some(i);
        }
    }
    fullest
}

/// Whether the report's warning / reached status still holds at `now`: while the window it is about lasts (once that
/// window started over, so did the status), or for a day when the report has no windows.
pub fn status_holds(limits: &UsageLimits, now: f64) -> bool {
    if limits.status == LimitStatus::Ok {
        return false;
    }
    match status_window(limits) {
        None => date_parse(&limits.at) + STATUS_ONLY_MS >= now,
        Some(about) => current_windows(limits, now).contains(&about),
    }
}

/// One item of the limit line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitItemKind<'a> {
    /// "5시간 한도 12%" (`first` names the limit: 한도), "주간 9%", "… (14:30 초기화)" (`resets_at`, es_i18n
    /// format_time).
    Window { index: usize, name: WindowName<'a>, first: bool, percent: i64, resets_at: Option<&'a str> },
    /// 사용 한도 도달 (a report without windows).
    Reached,
    /// 사용 한도 임박 (a report without windows).
    Near,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitItem<'a> {
    pub kind: LimitItemKind<'a>,
    pub level: LimitLevel,
}

fn valid_time(iso: Option<&str>) -> Option<&str> {
    iso.filter(|t| !date_parse(t).is_nan())
}

/// The limit line: each current window with its level; one at the warning level or over it also says when it starts
/// over. A provider's own warning or reached marks the window it is about while it holds (see status_holds; on its own
/// when the report has no windows). Empty = nothing to show.
pub fn limit_items(limits: Option<&UsageLimits>, now: f64) -> Vec<LimitItem<'_>> {
    let Some(limits) = limits else { return Vec::new() };
    let windows = current_windows(limits, now);
    let mut levels: Vec<LimitLevel> = windows.iter().map(|&i| level_of(js_round(limits.windows[i].used_percent))).collect();
    if status_holds(limits, now) {
        let level = if limits.status == LimitStatus::Reached { LimitLevel::Danger } else { LimitLevel::Warn };
        let Some(about) = status_window(limits) else {
            let kind = if limits.status == LimitStatus::Reached { LimitItemKind::Reached } else { LimitItemKind::Near };
            return vec![LimitItem { kind, level }];
        };
        if let Some(i) = windows.iter().position(|&w| w == about)
            && levels[i] != LimitLevel::Danger
        {
            levels[i] = level;
        }
    }
    windows
        .iter()
        .zip(levels)
        .enumerate()
        .map(|(n, (&index, level))| {
            let w = &limits.windows[index];
            let resets_at = if level == LimitLevel::Ok { None } else { valid_time(w.resets_at.as_deref()) };
            LimitItem { kind: LimitItemKind::Window { index, name: window_name(w), first: n == 0, percent: js_round(w.used_percent) as i64, resets_at }, level }
        })
        .collect()
}

/// The report's time for "14:30 기준" when it is LIMITS_AGED_MS old or older, else None.
pub fn limits_age(limits: &UsageLimits, now: f64) -> Option<&str> {
    let at = date_parse(&limits.at);
    (at.is_finite() && now - at >= LIMITS_AGED_MS).then_some(limits.at.as_str())
}

/// The next moment (Unix ms) after `now` at which the limit line changes by itself (a window resets, …), or None.
pub fn next_limits_change(limits: &UsageLimits, now: f64) -> Option<f64> {
    let at = date_parse(&limits.at);
    let windows = limits.windows.iter().map(|w| {
        let resets = resets_ms(w);
        if resets.is_nan() { at + f64::from(w.minutes) * 60_000. } else { resets }
    });
    [at + LIMITS_AGED_MS, at + STATUS_ONLY_MS].into_iter().chain(windows).filter(|t| t.is_finite() && *t > now).reduce(f64::min)
}

/// A line of the limit line's tooltip: "5시간: 12% 사용 · 14:30에 초기화".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitsTitleWindow<'a> {
    pub index: usize,
    pub name: WindowName<'a>,
    pub percent: i64,
    pub resets_at: Option<&'a str>,
}

/// The note closing the tooltip while the provider's own status holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitsNote {
    /// 한도에 도달했어요. …
    Reached,
    /// 한도에 가까워졌어요.
    Near,
}

/// Tooltip of the limit line: "{provider} 사용 한도 ({at} 기준)", when each window starts over, the note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitsTitle<'a> {
    pub at: &'a str,
    pub windows: Vec<LimitsTitleWindow<'a>>,
    pub note: Option<LimitsNote>,
}

pub fn limits_title(limits: &UsageLimits, now: f64) -> LimitsTitle<'_> {
    let windows = current_windows(limits, now)
        .into_iter()
        .map(|index| {
            let w = &limits.windows[index];
            LimitsTitleWindow { index, name: window_name(w), percent: js_round(w.used_percent) as i64, resets_at: valid_time(w.resets_at.as_deref()) }
        })
        .collect();
    let note = status_holds(limits, now).then_some(if limits.status == LimitStatus::Reached { LimitsNote::Reached } else { LimitsNote::Near });
    LimitsTitle { at: &limits.at, windows, note }
}

/// The newest limits report of each provider (by provider id).
pub type LatestLimits = BTreeMap<String, UsageLimits>;

/// The later of two reports (by `at`); `a` when they are equally old (or either time is unreadable).
pub fn newer_limits<'a>(a: Option<&'a UsageLimits>, b: Option<&'a UsageLimits>) -> Option<&'a UsageLimits> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if date_parse(&b.at) > date_parse(&a.at) { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// Keeps `limits` of `provider` in `latest` when they are newer than what it has; false when nothing changed.
pub fn with_latest_limits(latest: &mut LatestLimits, provider: &str, limits: Option<&UsageLimits>) -> bool {
    let Some(limits) = limits else { return false };
    if latest.get(provider).is_some_and(|cur| date_parse(&limits.at).partial_cmp(&date_parse(&cur.at)) != Some(Ordering::Greater)) {
        return false;
    }
    latest.insert(provider.to_string(), limits.clone());
    true
}

/// A token count of stored JSON: a finite number ≥ 0 (rounded half up), else None.
pub fn token_count(value: &Value) -> Option<u64> {
    let n = value.as_f64().filter(|n| n.is_finite() && *n >= 0.)?;
    Some(js_round(n) as u64)
}

fn read_limit_window(value: &Value) -> Option<LimitWindow> {
    let raw = value.as_object()?;
    let minutes = raw.get("minutes").and_then(token_count).filter(|&m| m > 0)?;
    let used_percent = raw.get("usedPercent").and_then(Value::as_f64)?;
    let text = |key: &str| raw.get(key).and_then(Value::as_str);
    Some(LimitWindow {
        minutes: u32::try_from(minutes).unwrap_or(u32::MAX),
        used_percent,
        resets_at: valid_time(text("resetsAt")).map(str::to_string),
        label: text("label").filter(|l| !l.is_empty()).map(str::to_string),
        binding: raw.get("binding") == Some(&Value::Bool(true)),
    })
}

/// UsageLimits read from stored JSON (the app's saved LatestLimits): None unless `at` is a time and `windows` a list;
/// an unknown status is 'ok', malformed windows are dropped.
pub fn read_usage_limits(value: &Value) -> Option<UsageLimits> {
    let raw = value.as_object()?;
    let at = raw.get("at").and_then(Value::as_str).filter(|at| !date_parse(at).is_nan())?;
    let windows = raw.get("windows").and_then(Value::as_array)?;
    let status = match raw.get("status").and_then(Value::as_str) {
        Some("warning") => LimitStatus::Warning,
        Some("reached") => LimitStatus::Reached,
        _ => LimitStatus::Ok,
    };
    Some(UsageLimits { at: at.to_string(), status, windows: windows.iter().filter_map(read_limit_window).collect() })
}

/// LatestLimits read from storage (well-formed reports only).
pub fn read_latest_limits(value: &Value) -> LatestLimits {
    let Some(raw) = value.as_object() else { return LatestLimits::new() };
    raw.iter().filter_map(|(provider, limits)| Some((provider.clone(), read_usage_limits(limits)?))).collect()
}

// ---------------------------------------------------------------------------
// The usage bar under the composer
// ---------------------------------------------------------------------------

/// "이 대화 12.3만 토큰 · 5시간 한도 12% · 주간 9%" under the composer.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageBar<'a> {
    /// The session's totals with the streaming turn's tokens (session_usage_summary).
    pub total: Option<SessionUsage>,
    /// limit_items; when there are any, the tooltip is limits_title.
    pub items: Vec<LimitItem<'a>>,
    /// limits_age (only with items).
    pub age: Option<&'a str>,
}

/// The usage bar: the saved totals plus the turn streaming now (`live`; `live_priming` = it feeds the deck) and the
/// account's newest limits; None when neither is known (sessions made before usage was recorded, providers that report
/// none).
pub fn usage_bar<'a>(usage: Option<&SessionUsage>, live: Option<&TokenUsage>, live_priming: bool, limits: Option<&'a UsageLimits>, now: f64) -> Option<UsageBar<'a>> {
    let total = add_session_usage(usage, live, live_priming);
    let items = limit_items(limits, now);
    if total.is_none() && items.is_empty() {
        return None;
    }
    let age = if items.is_empty() { None } else { limits.and_then(|l| limits_age(l, now)) };
    Some(UsageBar { total, items, age })
}

/// When to draw the usage bar again by itself (a second after the line changes), or None.
pub fn usage_bar_redraw_at(limits: Option<&UsageLimits>, now: f64) -> Option<f64> {
    limits.and_then(|l| next_limits_change(l, now)).map(|next| next.max(now) + 1000.)
}
