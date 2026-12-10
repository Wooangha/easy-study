//! The rest of web/src/lib/providerChoice.ts (es_core::providers has the choice in effect): picking a model, storing
//! the choice as it is typed, reading a stored one; the LLM switch of an open session (LlmSwitchDialog.tsx) and the
//! button of the LLM for new chats (NewSessionLlm.tsx).

use serde_json::Value;

use crate::memo_list::js_space;
use crate::providers::{ProviderChoice, effective_choice, supported_effort};
use crate::types::{ProviderInfo, SessionSummary};

/// A new choice from the pickers; without `effort` (a model being typed by hand) the stored one stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderChoiceUpdate {
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
}

impl From<ProviderChoice> for ProviderChoiceUpdate {
    fn from(c: ProviderChoice) -> Self {
        ProviderChoiceUpdate { provider: c.provider, model: c.model, effort: Some(c.effort) }
    }
}

/// The choice after picking another model: the effort stays when the new model supports it, else 기본값.
pub fn with_model(info: &ProviderInfo, choice: &ProviderChoice, model: &str) -> ProviderChoice {
    ProviderChoice { provider: choice.provider.clone(), model: model.to_string(), effort: supported_effort(info, model, &choice.effort) }
}

/// The choice to store for `next`. Without an effort (the model text box, on every keystroke) the level the user picked
/// stays, taken from the stored choice rather than the effective one: a partly typed name can be a listed model without
/// that level, and effective_choice already shows and sends 기본값 while the model lacks it. Another provider starts at
/// 기본값.
pub fn stored_choice(stored: Option<&ProviderChoice>, next: &ProviderChoiceUpdate) -> ProviderChoice {
    let effort = match &next.effort {
        Some(e) => e.clone(),
        None => stored.filter(|s| s.provider == next.provider).map(|s| s.effort.clone()).unwrap_or_default(),
    };
    ProviderChoice { provider: next.provider.clone(), model: next.model.clone(), effort }
}

/// A stored choice (versions before the effort choice stored none: 기본값); None when the value is not a choice.
pub fn parse_stored_choice(value: &Value) -> Option<ProviderChoice> {
    let v = value.as_object()?;
    let text = |key: &str| v.get(key).and_then(Value::as_str);
    Some(ProviderChoice { provider: text("provider")?.to_string(), model: text("model")?.to_string(), effort: text("effort").unwrap_or_default().to_string() })
}

/// The LLM a session runs on, as a choice (an absent effort = 기본값): where the LLM switch dialog starts.
pub fn session_choice(session: &SessionSummary) -> ProviderChoice {
    ProviderChoice { provider: session.provider.clone(), model: session.model.clone(), effort: session.effort.clone().unwrap_or_default() }
}

/// The LLM switch dialog (이 대화의 LLM 바꾸기) with the picker at `stored` (it starts at session_choice and follows
/// stored_choice) for a session on `current`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchDialog {
    /// What the picker shows and 바꾸기 applies: the picker's rules (a level the model lacks reads as 기본값; an
    /// unavailable provider gives way to the first available one, so a session on a provider that went away can be moved
    /// off it). None while the providers are unknown or none is available.
    pub choice: Option<ProviderChoice>,
    /// 바꾸기 works: the choice differs from the session's LLM (the server would answer a no-op).
    pub changed: bool,
}

pub fn switch_dialog(providers: Option<&[ProviderInfo]>, stored: &ProviderChoice, current: &ProviderChoice) -> SwitchDialog {
    let choice = providers.and_then(|p| effective_choice(p, Some(stored)));
    let changed = choice.as_ref().is_some_and(|c| c != current);
    SwitchDialog { choice, changed }
}

/// "Claude Code (구독)" → "Claude Code": the LLM button keeps the product name; its panel shows the whole label. (The
/// last parenthesised part with the spaces around it, as `/\s*\([^)]*\)\s*$/`; the label itself when nothing is left.)
pub fn short_provider_label(label: &str) -> &str {
    for (open, _) in label.match_indices('(') {
        let Some(close) = label[open..].find(')') else { break };
        if label[open + close + 1..].chars().all(js_space) {
            let head = label[..open].trim_end_matches(js_space);
            return if head.is_empty() { label } else { head };
        }
    }
    label
}

/// The button of the LLM for new chats (next to the empty chat's 세션 시작).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewSessionLlm<'a> {
    /// No provider information: LLM 확인 중… while it loads (`loading`), else LLM 정보 없음.
    Unknown { loading: bool },
    /// "Codex · GPT-6-Luna": the provider's short label (None: LLM 없음) and the model's label, or the model as typed
    /// ('' = none shown). Its title is the whole choice (providerWithModel), or 사용 가능한 LLM 없음.
    Button { provider: Option<&'a str>, model: &'a str },
}

pub fn new_session_llm<'a>(providers: Option<&'a [ProviderInfo]>, loading: bool, choice: Option<&'a ProviderChoice>) -> NewSessionLlm<'a> {
    let Some(providers) = providers else { return NewSessionLlm::Unknown { loading } };
    let current = choice.and_then(|c| providers.iter().find(|p| p.id == c.provider));
    let model_id = choice.map_or("", |c| c.model.as_str());
    let model = current.and_then(|p| p.models.iter().find(|m| m.id == model_id)).map(|m| m.label.as_str());
    NewSessionLlm::Button { provider: current.map(|p| short_provider_label(&p.label)), model: model.or(choice.map(|c| c.model.as_str())).unwrap_or_default() }
}
