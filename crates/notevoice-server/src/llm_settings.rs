//! Which LLM provider to use, and its credentials, from the settings table.
//!
//! Keys (all optional, editable in Settings → AI providers):
//! `llm.provider`, `llm.model`, `llm.<provider>.api_key`,
//! `llm.openai_compatible.base_url`, and `summary.templates` (JSON list of
//! `{ "id", "name", "prompt" }` user templates). API keys are only ever sent
//! to the engine for the provider that needs them, per request.

use serde::Deserialize;

use crate::state::AppState;

#[derive(Debug, Clone, Default)]
pub struct LlmChoice {
    pub provider: String,
    pub model: String,
    pub api_key: String,
    pub base_url: String,
}

fn setting(state: &AppState, key: &str) -> String {
    state.db.get_setting(key).ok().flatten().unwrap_or_default()
}

/// Request override, then the stored choice, then the environment default.
pub fn resolve(state: &AppState, provider: Option<&str>, model: Option<&str>) -> LlmChoice {
    let provider = provider
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .or_else(|| Some(setting(state, "llm.provider")).filter(|p| !p.is_empty()))
        .unwrap_or_else(|| state.settings.default_summary_provider.clone());
    let model = model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| setting(state, &format!("llm.{}.model", key_name(&provider))));
    let api_key = setting(state, &format!("llm.{}.api_key", key_name(&provider)));
    let base_url = if provider == "openai-compatible" {
        setting(state, "llm.openai_compatible.base_url")
    } else {
        String::new()
    };
    LlmChoice {
        provider,
        model,
        api_key,
        base_url,
    }
}

fn key_name(provider: &str) -> String {
    provider.replace('-', "_")
}

#[derive(Deserialize)]
struct Template {
    id: String,
    #[serde(default)]
    prompt: String,
}

/// `custom:<id>` templates resolve to the stored prompt; built-ins return None.
pub fn custom_template(state: &AppState, template: &str) -> Option<String> {
    let id = template.strip_prefix("custom:")?;
    let raw = setting(state, "summary.templates");
    let templates: Vec<Template> = serde_json::from_str(&raw).ok()?;
    templates
        .into_iter()
        .find(|t| t.id == id)
        .map(|t| t.prompt)
        .filter(|p| !p.trim().is_empty())
}
