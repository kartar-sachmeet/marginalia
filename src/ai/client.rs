//! Sends one structured request to whichever AI service is chosen (see
//! `provider`) and returns the JSON object the model produced under a schema.
//! Each service's HTTP shape lives in `wire/`; this file holds what they share.

use super::provider::{self, Provider, Settings};
use super::wire;
use serde_json::Value;
use std::time::Duration;

/// Requests with thinking can take a while; the tablet waits patiently.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(900);
/// Thinking counts towards this too. As high as every supported service allows.
pub const MAX_OUTPUT_TOKENS: u32 = 64_000;

/// How hard the model should think; only services with an effort setting use it.
#[derive(Debug, Clone, Copy)]
pub enum Effort {
    Medium,
    High,
}

impl Effort {
    /// What every service calls it.
    pub fn name(self) -> &'static str {
        match self {
            Effort::Medium => "medium",
            Effort::High => "high",
        }
    }
}

/// One piece of the user's message.
#[derive(Debug, Clone)]
pub enum Part {
    Text(String),
    /// A PNG image.
    Image(Vec<u8>),
}

impl Part {
    pub fn text(text: &str) -> Self {
        Part::Text(text.to_owned())
    }

    pub fn base64_image(png: &[u8]) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(png)
    }
}

/// What a request asks for, independent of the service.
pub struct Prompt<'a> {
    pub system: &'a str,
    pub parts: &'a [Part],
    pub schema: Value,
    pub effort: Effort,
}

/// An HTTP POST ready to send.
pub struct HttpRequest {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

/// A request and how to read its service's response.
struct Exchange {
    http: HttpRequest,
    extract: fn(&Value, &str) -> Result<Value, String>,
}

pub struct Client {
    settings: Settings,
    agent: ureq::Agent,
}

impl Client {
    pub fn from_config() -> Result<Self, String> {
        let settings = provider::settings()?;
        Ok(Self { settings, agent: ureq::AgentBuilder::new().timeout(REQUEST_TIMEOUT).build() })
    }

    pub fn structured(&self, prompt: Prompt) -> Result<Value, String> {
        let settings = &self.settings;
        let request = match settings.provider {
            Provider::ClaudePlan | Provider::CodexPlan | Provider::AntigravityPlan => return wire::plan::answer(settings, &prompt),
            Provider::Anthropic => Exchange { http: wire::anthropic::request(settings, &prompt), extract: wire::anthropic::extract },
            Provider::Gemini => Exchange { http: wire::gemini::request(settings, &prompt), extract: wire::gemini::extract },
            Provider::OpenAi | Provider::OpenRouter => Exchange { http: wire::openai::request(settings, &prompt), extract: wire::openai::extract },
        };
        let response = self.send(request.http)?;
        (request.extract)(&response, settings.provider.display_name())
    }

    fn send(&self, request: HttpRequest) -> Result<Value, String> {
        let mut call = self.agent.post(&request.url).set("content-type", "application/json");
        for (name, value) in &request.headers {
            call = call.set(name, value);
        }
        match call.send_json(request.body) {
            Ok(ok) => ok.into_json().map_err(|e| format!("unreadable response: {e}")),
            Err(ureq::Error::Status(code, error)) => Err(describe_http_error(&self.settings, code, error)),
            Err(error) => Err(format!("network error: {error}")),
        }
    }
}

fn describe_http_error(settings: &Settings, code: u16, response: ureq::Response) -> String {
    let name = settings.provider.display_name();
    // All supported services put a readable reason at error.message.
    let detail = response
        .into_json::<Value>()
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    match code {
        401 | 403 => format!("The {name} API key was rejected ({code})."),
        404 => format!("{name} doesn't know the model \"{}\" (404). Set \"model\" in the config. {detail}", settings.model),
        429 => format!("Rate limited by {name}; try again in a moment."),
        500..=599 => format!("{name} had a server error ({code}); try again."),
        _ => format!("{name} error {code}: {detail}"),
    }
}

/// Parses the model's JSON answer. Tolerates a ```json fence, which some
/// models behind OpenRouter add even when asked for bare JSON.
pub fn parse_reply(text: &str, name: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    let unfenced = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .unwrap_or(trimmed);
    serde_json::from_str(unfenced.trim()).map_err(|e| format!("{name}'s reply was not valid JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_with_or_without_a_code_fence() {
        assert_eq!(parse_reply("{\"a\":1}", "X").unwrap()["a"], 1);
        assert_eq!(parse_reply("```json\n{\"a\":2}\n```", "X").unwrap()["a"], 2);
        assert!(parse_reply("nope", "X").unwrap_err().contains("X's reply"));
    }
}
