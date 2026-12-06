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
//! variables in [`Provider::key_env`] work too. `"model"` is optional. The quick
//! menu switches between the services that have a key; that choice is
//! remembered and wins over `"provider"`.

use crate::config;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    Gemini,
    OpenAi,
    OpenRouter,
}

const ALL: [Provider; 4] = [Provider::Anthropic, Provider::Gemini, Provider::OpenAi, Provider::OpenRouter];

const NO_KEY_HELP: &str = "No AI key set up. Add one to ~/.config/marginalia/config.json, e.g. \
{\"provider\": \"anthropic\", \"anthropic\": {\"api_key\": \"...\"}} (gemini, openai and openrouter work too).";

impl Provider {
    /// The name used in the config file and the remembered choice.
    pub fn id(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::Gemini => "gemini",
            Provider::OpenAi => "openai",
            Provider::OpenRouter => "openrouter",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Claude",
            Provider::Gemini => "Gemini",
            Provider::OpenAi => "ChatGPT",
            Provider::OpenRouter => "OpenRouter",
        }
    }

    fn key_env(self) -> &'static str {
        match self {
            Provider::Anthropic => "ANTHROPIC_API_KEY",
            Provider::Gemini => "GEMINI_API_KEY",
            Provider::OpenAi => "OPENAI_API_KEY",
            Provider::OpenRouter => "OPENROUTER_API_KEY",
        }
    }

    /// Used when the config names no model. Gemini's and OpenRouter's are
    /// aliases that follow their current recommended model.
    fn default_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-opus-5-5",
            Provider::Gemini => "gemini-flash-latest",
            Provider::OpenAi => "gpt-6.2-astra",
            Provider::OpenRouter => "openrouter/auto",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        ALL.into_iter().find(|provider| provider.id() == id.trim())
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
    let from_env = std::env::var(provider.key_env()).ok().and_then(|key| non_empty(&key));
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
    ALL.into_iter().filter(|&provider| api_key(config, provider).is_some()).collect()
}

/// The service in use: the remembered choice, else the config's `"provider"`,
/// else the first one with a key. Only services with a key are considered.
fn choose(config: Option<&Value>, remembered: Option<Provider>) -> Option<Provider> {
    let available = configured(config);
    let preferred = config.and_then(|c| c.get("provider")?.as_str()).and_then(Provider::from_id);
    [remembered, preferred].into_iter().flatten().find(|p| available.contains(p)).or_else(|| available.first().copied())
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
    let api_key = api_key(config.as_ref(), provider).ok_or(NO_KEY_HELP)?;
    Ok(Settings { provider, api_key, model: model(config.as_ref(), provider) })
}

/// Moves to the next service that has a key and remembers it.
pub fn switch_to_next() -> Option<Provider> {
    let config = config::config_json();
    let available = configured(config.as_ref());
    let current = choose(config.as_ref(), remembered_choice())?;
    let index = available.iter().position(|&p| p == current).unwrap_or(0);
    let next = available[(index + 1) % available.len()];
    let file = config::ai_provider_choice_file();
    let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&file, next.id()));
    if let Err(error) = saved {
        eprintln!("marginalia: could not remember the AI choice: {error}");
    }
    Some(next)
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
        assert_eq!(model(Some(&config), Provider::Gemini), "gemini-x");
        assert_eq!(model(Some(&config), Provider::Anthropic), "claude-opus-5-5");
    }
}
