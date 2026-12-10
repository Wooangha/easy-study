//! What the 정리본 (digest) panel shows and offers, from DigestInfo (DESIGN §11; web/src/lib/digestState.ts). The
//! texts are the app's (es_i18n): here only which one.

use crate::types::DigestInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DigestView {
    pub total: u32,
    pub failed: u32,
    pub done: u32,
    pub has_any: bool,
    pub running: bool,
    /// Every slide has a usable entry and the job ended normally.
    pub complete: bool,
    /// Every slide is there but the lecture summary still has to be (re)written: a plain (not forced) run then only
    /// writes the summary, so the panel offers that instead of a full redo.
    pub summary_pending: bool,
    /// summary_pending while an older summary is shown (written before the slides last changed).
    pub summary_outdated: bool,
}

pub fn digest_view(info: &DigestInfo, page_count: u32) -> DigestView {
    let total = if info.total > 0 { info.total } else { page_count };
    let failed = info.slides.iter().filter(|s| s.failed).count() as u32;
    let done = info.done.min(total);
    let complete = info.status == "ready" && failed == 0 && done >= total;
    let summary_pending = complete && (info.summary.is_none() || info.error.is_some());
    DigestView {
        total,
        failed,
        done,
        has_any: !info.slides.is_empty(),
        running: info.status == "running",
        complete,
        summary_pending,
        summary_outdated: summary_pending && info.summary.is_some(),
    }
}

/// The non-forced start button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinueLabel {
    /// 이어서 만들기.
    Continue,
    /// 실패한 슬라이드 다시.
    RetryFailed,
    /// 강의 요약 다시 만들기.
    RedoSummary,
    /// 강의 요약 만들기.
    MakeSummary,
}

/// None when there is nothing to continue (only 다시 만들기).
pub fn continue_label(info: &DigestInfo, v: &DigestView) -> Option<ContinueLabel> {
    if v.running || (v.complete && !v.summary_pending) {
        return None;
    }
    Some(if v.done < v.total || info.status != "ready" {
        ContinueLabel::Continue
    } else if v.failed > 0 {
        ContinueLabel::RetryFailed
    } else if v.summary_outdated {
        ContinueLabel::RedoSummary
    } else {
        ContinueLabel::MakeSummary
    })
}

/// The status headline (the counts are the progress bar's while it shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusLabel {
    Running,
    Failed(u32),
    Partial,
    SummaryOutdated(u32),
    NoSummary(u32),
    Complete(u32),
    Aborted,
    Error,
    None,
}

pub fn status_label(info: &DigestInfo, v: &DigestView) -> StatusLabel {
    match info.status.as_str() {
        "running" => StatusLabel::Running,
        "ready" if v.failed > 0 => StatusLabel::Failed(v.failed),
        "ready" if !v.complete => StatusLabel::Partial,
        "ready" if v.summary_outdated => StatusLabel::SummaryOutdated(v.total),
        "ready" if v.summary_pending => StatusLabel::NoSummary(v.total),
        "ready" => StatusLabel::Complete(v.total),
        "aborted" => StatusLabel::Aborted,
        "error" => StatusLabel::Error,
        _ => StatusLabel::None,
    }
}

/// What the summary-only button does, under the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteHint {
    Outdated,
    Missing,
}

/// The note under the status line: the server's message as it is (a full sentence), and the hint when the summary is
/// what is missing. None while it runs.
pub fn digest_note(info: &DigestInfo, v: &DigestView) -> Option<(String, Option<NoteHint>)> {
    let message = info.error.clone()?;
    if v.running {
        return None;
    }
    let hint = if v.summary_outdated {
        Some(NoteHint::Outdated)
    } else if v.summary_pending {
        Some(NoteHint::Missing)
    } else {
        None
    };
    Some((message, hint))
}

/// What happened between two looks at a digest that was running (the panel says so once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    Done,
    DoneWithFailures(u32),
    Failed,
}

pub fn finished(before: Option<&str>, info: &DigestInfo) -> Option<Finished> {
    if before != Some("running") || info.status == "running" {
        return None;
    }
    match info.status.as_str() {
        "ready" => {
            let failed = info.slides.iter().filter(|s| s.failed).count() as u32;
            Some(if failed > 0 { Finished::DoneWithFailures(failed) } else { Finished::Done })
        }
        "error" => Some(Finished::Failed),
        _ => None,
    }
}
