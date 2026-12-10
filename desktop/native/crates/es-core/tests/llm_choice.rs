//! The LLM choice (es_core::providers, es_core::llm_choice): the cases of web/tests/provider-choice.test.ts, and the
//! LLM button of NewSessionLlm.tsx. (How an LLM is named, providerWithModel, is es_i18n's.)

use es_core::llm_choice::{NewSessionLlm, ProviderChoiceUpdate, SwitchDialog, new_session_llm, parse_stored_choice, session_choice, short_provider_label, stored_choice, switch_dialog, with_model};
use es_core::providers::{ProviderChoice, effective_choice, effort_options, supported_effort};
use es_core::types::{EffortOption, ModelOption, ProviderInfo, SessionSummary};
use serde_json::json;

fn effort(id: &str, label: &str) -> EffortOption {
    EffortOption { id: id.into(), label: label.into(), description: None }
}

fn model(id: &str, label: &str, efforts: Option<&[&str]>) -> ModelOption {
    ModelOption { id: id.into(), label: label.into(), description: None, efforts: efforts.map(|e| e.iter().map(|s| s.to_string()).collect()) }
}

fn codex() -> ProviderInfo {
    ProviderInfo {
        id: "codex".into(),
        label: "Codex".into(),
        kind: "cli".into(),
        available: true,
        reason: None,
        version: None,
        models: vec![
            model("", "Codex 설정 기본값 (GPT-Big)", Some(&["low", "medium", "high", "ultra"])),
            model("gpt-big", "GPT-Big", Some(&["low", "medium", "high", "ultra"])),
            model("gpt-small", "GPT-Small", Some(&["low", "medium"])),
            model("gpt-none", "GPT-None", Some(&[])),
        ],
        default_model: String::new(),
        efforts: Some(vec![effort("low", "낮음"), effort("medium", "보통"), effort("high", "높음"), effort("ultra", "울트라")]),
    }
}

fn claude() -> ProviderInfo {
    ProviderInfo {
        id: "claude-code".into(),
        label: "Claude Code (구독)".into(),
        models: vec![model("", "CLI 기본값", None), model("haiku", "Haiku", Some(&[]))],
        efforts: Some(vec![effort("high", "높음"), effort("max", "최대")]),
        ..codex()
    }
}

fn api() -> ProviderInfo {
    ProviderInfo { id: "openai-api".into(), label: "OpenAI API".into(), kind: "api".into(), models: Vec::new(), default_model: "gpt-5".into(), efforts: None, ..codex() }
}

fn choice(provider: &str, model: &str, effort: &str) -> ProviderChoice {
    ProviderChoice { provider: provider.into(), model: model.into(), effort: effort.into() }
}

fn update(provider: &str, model: &str, effort: Option<&str>) -> ProviderChoiceUpdate {
    ProviderChoiceUpdate { provider: provider.into(), model: model.into(), effort: effort.map(str::to_string) }
}

fn ids(options: Vec<&EffortOption>) -> Vec<&str> {
    options.into_iter().map(|e| e.id.as_str()).collect()
}

fn session(provider: &str, model: &str, effort: Option<&str>) -> SessionSummary {
    SessionSummary {
        id: "s".into(),
        doc_id: "d".into(),
        title: "대화".into(),
        provider: provider.into(),
        model: model.into(),
        effort: effort.map(str::to_string),
        created_at: String::new(),
        updated_at: String::new(),
        message_count: 0,
        primed: true,
        usage: None,
        limits: None,
        switches: Vec::new(),
    }
}

#[test]
fn a_listed_model_offers_the_levels_it_supports_a_typed_in_one_all_of_the_providers_an_api_provider_none() {
    let (codex, claude, api) = (codex(), claude(), api());
    assert_eq!(ids(effort_options(&codex, "gpt-small")), ["low", "medium"]);
    assert_eq!(ids(effort_options(&codex, "")), ["low", "medium", "high", "ultra"]);
    assert!(effort_options(&codex, "gpt-none").is_empty());
    assert_eq!(ids(effort_options(&codex, "my-model")), ["low", "medium", "high", "ultra"]);
    assert_eq!(ids(effort_options(&claude, "")), ["high", "max"], "no list on the model = every level");
    assert!(effort_options(&claude, "haiku").is_empty());
    assert!(effort_options(&api, "gpt-5").is_empty());
}

#[test]
fn changing_the_model_keeps_the_effort_when_the_new_model_supports_it_else_the_default() {
    let codex = codex();
    let ultra = choice("codex", "gpt-big", "ultra");
    assert_eq!(with_model(&codex, &ultra, "gpt-small"), choice("codex", "gpt-small", ""));
    assert_eq!(with_model(&codex, &choice("codex", "gpt-big", "medium"), "gpt-small"), choice("codex", "gpt-small", "medium"));
    assert_eq!(with_model(&codex, &ultra, "typed-model"), choice("codex", "typed-model", "ultra"));
    assert_eq!(supported_effort(&codex, "gpt-none", "low"), "");
    assert_eq!(supported_effort(&codex, "gpt-big", ""), "");
}

#[test]
fn typing_a_model_keeps_the_picked_effort_even_through_a_prefix_that_is_a_listed_model_without_it() {
    // The text box stores every keystroke: 'gpt-small' lacks ultra, 'gpt-small-2' is typed in.
    let providers = [codex()];
    let mut stored = choice("codex", "gpt-big", "ultra");
    let typed = "gpt-small-2";
    let mut shown = Vec::new();
    for i in 1..=typed.len() {
        stored = stored_choice(Some(&stored), &update("codex", &typed[..i], None));
        shown.push(effective_choice(&providers, Some(&stored)).map(|c| c.effort).unwrap_or_default());
    }
    assert_eq!(shown[8], "", "'gpt-small' shows (and sends) 기본값");
    assert_eq!(effective_choice(&providers, Some(&stored)), Some(choice("codex", "gpt-small-2", "ultra")));
    // A picked effort is stored as is; another provider starts at 기본값.
    assert_eq!(stored_choice(Some(&stored), &update("codex", "x", Some("low"))), choice("codex", "x", "low"));
    assert_eq!(stored_choice(Some(&stored), &update("claude-code", "opus-x", None)), choice("claude-code", "opus-x", ""));
    assert_eq!(stored_choice(None, &update("codex", "x", None)), choice("codex", "x", ""));
}

#[test]
fn a_choice_stored_before_efforts_existed_has_the_default_anything_else_is_no_choice() {
    assert_eq!(parse_stored_choice(&json!({ "provider": "codex", "model": "gpt-big" })), Some(choice("codex", "gpt-big", "")));
    assert_eq!(parse_stored_choice(&json!({ "provider": "codex", "model": "", "effort": "high" })), Some(choice("codex", "", "high")));
    assert_eq!(parse_stored_choice(&json!({ "provider": "codex", "model": "", "effort": 3 })), Some(choice("codex", "", "")));
    for bad in [json!(null), json!("codex"), json!({}), json!({ "provider": "codex" }), json!({ "model": "" }), json!([1])] {
        assert_eq!(parse_stored_choice(&bad), None, "{bad}");
    }
}

#[test]
fn the_stored_choice_while_its_provider_is_available_else_the_first_available() {
    let (codex, claude, api) = (codex(), claude(), api());
    let stored = choice("codex", "gpt-big", "high");
    assert_eq!(effective_choice(&[claude.clone(), codex.clone()], Some(&stored)), Some(stored.clone()));
    // The catalog changed: the model no longer supports the stored level.
    let mut shrunk = codex.clone();
    shrunk.models[1].efforts = Some(vec!["low".into()]);
    assert_eq!(effective_choice(&[shrunk], Some(&stored)), Some(choice("codex", "gpt-big", "")));
    let gone = ProviderInfo { available: false, ..codex.clone() };
    assert_eq!(effective_choice(&[claude, gone], Some(&stored)), Some(choice("claude-code", "", "")));
    assert_eq!(effective_choice(std::slice::from_ref(&api), None), Some(choice("openai-api", "gpt-5", "")));
    assert_eq!(effective_choice(&[ProviderInfo { available: false, ..api }], Some(&stored)), None);
}

#[test]
fn starts_from_the_sessions_llm_and_applies_only_a_different_choice() {
    let (codex, claude) = (codex(), claude());
    assert_eq!(session_choice(&session("codex", "gpt-big", None)), choice("codex", "gpt-big", ""));
    assert_eq!(session_choice(&session("codex", "", Some("high"))), choice("codex", "", "high"));
    let current = session_choice(&session("codex", "gpt-big", Some("high")));
    let providers = [claude.clone(), codex.clone()];
    let dialog = |stored: &ProviderChoice| switch_dialog(Some(&providers), stored, &current);
    assert_eq!(dialog(&current), SwitchDialog { choice: Some(current.clone()), changed: false });
    assert!(dialog(&choice("codex", "gpt-big", "")).changed);
    assert!(dialog(&choice("codex", "gpt-small", "high")).changed);
    assert!(dialog(&choice("claude-code", "gpt-big", "high")).changed);
    assert_eq!(switch_dialog(None, &current, &current), SwitchDialog { choice: None, changed: false }, "providers unknown");
    // The dialog shows the picker's rules on top: a provider that went away gives way to the first available one (so
    // the session can be moved off it), a level the model lacks reads as 기본값.
    let gone = ProviderInfo { available: false, reason: Some("claude not found".into()), ..claude };
    let moved = switch_dialog(Some(&[gone, codex.clone()]), &session_choice(&session("claude-code", "opus", Some("max"))), &current);
    assert_eq!(moved.choice, Some(choice("codex", "", "")));
    let lacking = switch_dialog(Some(&providers), &session_choice(&session("codex", "gpt-none", Some("low"))), &current);
    assert_eq!(lacking.choice, Some(choice("codex", "gpt-none", "")));
    // Picking a model in the dialog keeps the level as the top bar does (stored_choice).
    assert_eq!(stored_choice(Some(&current), &with_model(&codex, &current, "gpt-small").into()), choice("codex", "gpt-small", ""));
}

#[test]
fn the_llm_button_keeps_the_product_name() {
    let cases = [
        ("Claude Code (구독)", "Claude Code"),
        ("Codex", "Codex"),
        ("(구독)", "(구독)"),
        ("  (x)  ", "  (x)  "),
        ("A (x) (y)", "A (x)"),
        ("A ((x)", "A"),
        ("A (x) y", "A (x) y"),
        ("A (x)\n", "A"),
        ("A(x)", "A"),
        ("A (x", "A (x"),
        ("A (x) (y", "A (x) (y"),
        ("OpenAI API (키) ", "OpenAI API"),
        ("Claude\u{a0}(구독)", "Claude"),
        ("A (x)\u{85}", "A (x)\u{85}"),
        ("A (b) c (d)", "A (b) c"),
    ];
    // JavaScript's answers (label.replace(/\s*\([^)]*\)\s*$/, '') || label).
    for (label, short) in cases {
        assert_eq!(short_provider_label(label), short, "{label:?}");
    }
    let providers = [codex(), claude()];
    assert_eq!(new_session_llm(None, true, None), NewSessionLlm::Unknown { loading: true });
    let picked = choice("claude-code", "haiku", "");
    assert_eq!(new_session_llm(Some(&providers), false, Some(&picked)), NewSessionLlm::Button { provider: Some("Claude Code"), model: "Haiku" });
    let typed = choice("codex", "gpt-9", "high");
    assert_eq!(new_session_llm(Some(&providers), false, Some(&typed)), NewSessionLlm::Button { provider: Some("Codex"), model: "gpt-9" });
    let default = choice("codex", "", "");
    assert_eq!(new_session_llm(Some(&providers), false, Some(&default)), NewSessionLlm::Button { provider: Some("Codex"), model: "Codex 설정 기본값 (GPT-Big)" });
    assert_eq!(new_session_llm(Some(&providers), false, None), NewSessionLlm::Button { provider: None, model: "" });
}
