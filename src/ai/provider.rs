//! Which AI service answers: Claude (Anthropic), Gemini, ChatGPT (OpenAI) or
//! OpenRouter.
//!
//! Keys live in `~/.config/marginalia/config.json`, one section per service:
//!
//! ```json
//! { "provider": "gemini",
//!   "anthropic":  { "api_key": "sk-ant-..." },
//!   "gemini":     { "api_key": "...", "model": "gemini-flash-latest" },
//!   "openai":     { "api_key": "sk-..." },
//!   "openrouter": { "api_key": "sk-or-...", "model": "openrouter/auto" } }
//! ```
//!
//! A top-level `"api_key"` still counts as the Claude key, and the environment
//! variables in [`Provider::key_env`] work too. `"model"` is optional.
//!
//! The owner's Claude, ChatGPT and Google plans (`claude-plan`, `codex-plan`,
//! `antigravity-plan`) need no key here: the computer's agent hub answers with
//! the tools signed in there (see `wire::plan`). The settings panel and the quick
//! menu choose among the plans and the services that have a key; that choice is
//! remembered and wins over `"provider"`.

use crate::config;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    ClaudePlan,
    CodexPlan,
    AntigravityPlan,
    Anthropic,
    Gemini,
    OpenAi,
    OpenRouter,
}

pub const PLANS: [Provider; 3] = [Provider::ClaudePlan, Provider::CodexPlan, Provider::AntigravityPlan];
const KEYED: [Provider; 4] = [Provider::Anthropic, Provider::Gemini, Provider::OpenAi, Provider::OpenRouter];

const NO_KEY_HELP: &str = "No AI key set up. Add one to ~/.config/marginalia/config.json, e.g. \
{\"provider\": \"anthropic\", \"anthropic\": {\"api_key\": \"...\"}} (gemini, openai and openrouter work too).";

impl Provider {
    /// The name used in the config file and the remembered choice.
    pub fn id(self) -> &'static str {
        match self {
            Provider::ClaudePlan => "claude-plan",
            Provider::CodexPlan => "codex-plan",
            Provider::AntigravityPlan => "antigravity-plan",
            Provider::Anthropic => "anthropic",
            Provider::Gemini => "gemini",
            Provider::OpenAi => "openai",
            Provider::OpenRouter => "openrouter",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Provider::ClaudePlan => "Claude",
            Provider::CodexPlan => "Codex",
            Provider::AntigravityPlan => "Antigravity",
            Provider::Anthropic => "Claude API",
            Provider::Gemini => "Gemini API",
            Provider::OpenAi => "ChatGPT API",
            Provider::OpenRouter => "OpenRouter",
        }
    }

    /// Whether it answers from the owner's plan rather than with an API key.
    fn is_plan(self) -> bool {
        PLANS.contains(&self)
    }

    fn key_env(self) -> Option<&'static str> {
        match self {
            Provider::ClaudePlan | Provider::CodexPlan | Provider::AntigravityPlan => None,
            Provider::Anthropic => Some("ANTHROPIC_API_KEY"),
            Provider::Gemini => Some("GEMINI_API_KEY"),
            Provider::OpenAi => Some("OPENAI_API_KEY"),
            Provider::OpenRouter => Some("OPENROUTER_API_KEY"),
        }
    }

    /// The longest answer its models can give, thinking included. The plans' own
    /// tools set theirs (for Claude, the hub does).
    pub fn max_output_tokens(self) -> u32 {
        match self {
            Provider::Gemini | Provider::OpenRouter => 65_536,
            _ => 128_000,
        }
    }

    /// Used when the config names no model. Gemini's and OpenRouter's are
    /// aliases that follow their current recommended model; so is "opus", and
    /// an empty name leaves the choice to the plan's own tool.
    fn default_model(self) -> &'static str {
        match self {
            Provider::ClaudePlan => "opus",
            Provider::CodexPlan | Provider::AntigravityPlan => "",
            Provider::Anthropic => "claude-opus-5-5",
            Provider::Gemini => "gemini-flash-latest",
            Provider::OpenAi => "gpt-6.2-astra",
            Provider::OpenRouter => "openrouter/auto",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        PLANS.into_iter().chain(KEYED).find(|provider| provider.id() == id.trim())
    }
}

/// Everything needed to call the chosen service.
#[derive(Debug, Clone)]
pub struct Settings {
    pub provider: Provider,
    pub api_key: String,
    pub model: String,
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn api_key(config: Option<&Value>, provider: Provider) -> Option<String> {
    let from_env = provider.key_env().and_then(|name| std::env::var(name).ok()).and_then(|key| non_empty(&key));
    let section_key = || config?.get(provider.id())?.get("api_key")?.as_str().and_then(non_empty);
    // Older configs held just {"api_key": ...} for Claude.
    let legacy_key = || (provider == Provider::Anthropic).then(|| config?.get("api_key")?.as_str().and_then(non_empty)).flatten();
    from_env.or_else(section_key).or_else(legacy_key)
}

fn model(config: Option<&Value>, provider: Provider) -> String {
    let configured = config.and_then(|c| c.get(provider.id())?.get("model")?.as_str().and_then(non_empty));
    configured.unwrap_or_else(|| provider.default_model().to_owned())
}

fn configured(config: Option<&Value>) -> Vec<Provider> {
    KEYED.into_iter().filter(|&provider| api_key(config, provider).is_some()).collect()
}

/// The service in use: the remembered choice, else the config's `"provider"`,
/// else the first one with a key. Only plans and services with a key are considered.
fn choose(config: Option<&Value>, remembered: Option<Provider>) -> Option<Provider> {
    let with_key = configured(config);
    let preferred = config.and_then(|c| c.get("provider")?.as_str()).and_then(Provider::from_id);
    [remembered, preferred].into_iter().flatten().find(|p| p.is_plan() || with_key.contains(p)).or_else(|| with_key.first().copied())
}

fn remembered_choice() -> Option<Provider> {
    std::fs::read_to_string(config::ai_provider_choice_file()).ok().as_deref().and_then(Provider::from_id)
}

pub fn current() -> Option<Provider> {
    choose(config::config_json().as_ref(), remembered_choice())
}

pub fn settings() -> Result<Settings, String> {
    let config = config::config_json();
    let provider = choose(config.as_ref(), remembered_choice()).ok_or(NO_KEY_HELP)?;
    let api_key = if provider.is_plan() { String::new() } else { api_key(config.as_ref(), provider).ok_or(NO_KEY_HELP)? };
    Ok(Settings { provider, api_key, model: model(config.as_ref(), provider) })
}

/// The services that have a key.
pub fn with_key() -> Vec<Provider> {
    configured(config::config_json().as_ref())
}

/// Moves to the next plan or service with a key and remembers it.
pub fn switch_to_next() {
    let available: Vec<Provider> = PLANS.into_iter().chain(with_key()).collect();
    let next = current().and_then(|current| available.iter().position(|&p| p == current)).map_or(0, |index| (index + 1) % available.len());
    remember(available[next]);
}

/// Makes `provider` the one AI notes use from now on.
pub fn remember(provider: Provider) {
    let file = config::ai_provider_choice_file();
    let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, provider.id()));
    if let Err(error) = saved {
        eprintln!("marginalia: could not remember the AI choice: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_services_with_keys_are_chosen_and_the_legacy_key_is_claude() {
        let config = json!({ "api_key": "a", "provider": "openai", "gemini": { "api_key": "g", "model": "gemini-x" } });
        assert_eq!(configured(Some(&config)), vec![Provider::Anthropic, Provider::Gemini]);
        assert_eq!(choose(Some(&config), None), Some(Provider::Anthropic), "openai has no key");
        assert_eq!(choose(Some(&config), Some(Provider::Gemini)), Some(Provider::Gemini));
        assert_eq!(choose(Some(&config), Some(Provider::CodexPlan)), Some(Provider::CodexPlan), "plans need no key");
        assert_eq!(choose(Some(&json!({ "provider": "claude-plan" })), None), Some(Provider::ClaudePlan));
        assert_eq!(choose(None, None), None);
        assert_eq!(model(Some(&config), Provider::Gemini), "gemini-x");
        assert_eq!(model(Some(&config), Provider::Anthropic), "claude-opus-5-5");
    }
}
