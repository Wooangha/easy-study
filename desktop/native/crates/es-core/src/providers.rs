//! The LLM chosen for new sessions and digests (web/src/lib/providerChoice.ts): provider, model, reasoning effort.

use serde::{Deserialize, Serialize};

use crate::types::{EffortOption, ProviderInfo};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderChoice {
    pub provider: String,
    /// '' = the provider's default.
    pub model: String,
    /// '' = the CLI's default (nothing is passed).
    #[serde(default)]
    pub effort: String,
}

/// The effort levels `model` can take (besides 기본값): those it supports, all of the provider's for a model typed in
/// by hand. Empty: no choice.
pub fn effort_options<'a>(info: &'a ProviderInfo, model: &str) -> Vec<&'a EffortOption> {
    let all = info.efforts.as_deref().unwrap_or_default();
    match info.models.iter().find(|m| m.id == model).and_then(|m| m.efforts.as_ref()) {
        Some(supported) => all.iter().filter(|e| supported.contains(&e.id)).collect(),
        None => all.iter().collect(),
    }
}

/// `effort` when `model` supports it, else '' (기본값).
pub fn supported_effort(info: &ProviderInfo, model: &str, effort: &str) -> String {
    if !effort.is_empty() && effort_options(info, model).iter().any(|e| e.id == effort) { effort.to_string() } else { String::new() }
}

/// The choice in effect: the stored one when its provider is available (with 기본값 effort when its model no longer
/// supports the stored one), else the first available provider with its default model. None when none is available.
pub fn effective_choice(providers: &[ProviderInfo], stored: Option<&ProviderChoice>) -> Option<ProviderChoice> {
    let mut available = providers.iter().filter(|p| p.available);
    if let Some(stored) = stored
        && let Some(info) = providers.iter().find(|p| p.available && p.id == stored.provider)
    {
        return Some(ProviderChoice { effort: supported_effort(info, &stored.model, &stored.effort), ..stored.clone() });
    }
    available.next().map(|p| ProviderChoice { provider: p.id.clone(), model: p.default_model.clone(), effort: String::new() })
}

/// A provider's name: the server's, else the known one, else its id.
pub fn provider_label(providers: &[ProviderInfo], id: &str) -> String {
    if let Some(p) = providers.iter().find(|p| p.id == id) {
        return p.label.clone();
    }
    match id {
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        "agy" => "agy",
        "anthropic-api" => "Claude API",
        "openai-api" => "OpenAI API",
        other => other,
    }
    .to_string()
}

/// An effort level's name: `known` (the app's own, in its language), else the provider's, else its id.
pub fn effort_name(providers: &[ProviderInfo], id: &str, effort: &str, known: impl Fn(&str) -> Option<&'static str>) -> String {
    if let Some(name) = known(effort) {
        return name.to_string();
    }
    providers
        .iter()
        .find(|p| p.id == id)
        .and_then(|p| p.efforts.as_ref()?.iter().find(|e| e.id == effort))
        .map_or_else(|| effort.to_string(), |e| e.label.clone())
}
