//! Claude Messages API. There is no official Rust SDK, so this follows the
//! documented HTTP shape directly.

use crate::ai::client::{parse_reply, Effort, HttpRequest, Part, Prompt, MAX_OUTPUT_TOKENS};
use crate::ai::provider::Settings;
use serde_json::{json, Value};

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
/// Lets the API retry a safety-declined request on a fallback model inside the same call.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::Medium => "medium",
        Effort::High => "high",
    }
}

fn content_block(part: &Part) -> Value {
    match part {
        Part::Text(text) => json!({ "type": "text", "text": text }),
        Part::Image(png) => json!({
            "type": "image",
            "source": { "type": "base64", "media_type": "image/png", "data": Part::base64_image(png) }
        }),
    }
}

pub fn request(settings: &Settings, prompt: &Prompt) -> HttpRequest {
    let body = json!({
        "model": settings.model,
        "max_tokens": MAX_OUTPUT_TOKENS,
        "system": prompt.system,
        "fallbacks": "default",
        "output_config": {
            "effort": effort_name(prompt.effort),
            "format": { "type": "json_schema", "schema": prompt.schema }
        },
        "messages": [{ "role": "user", "content": prompt.parts.iter().map(content_block).collect::<Vec<_>>() }]
    });
    HttpRequest {
        url: API_URL.into(),
        headers: vec![("x-api-key", settings.api_key.clone()), ("anthropic-version", API_VERSION.into()), ("anthropic-beta", FALLBACK_BETA.into())],
        body,
    }
}

/// Pulls the structured JSON out of a Messages response, checking why it stopped first.
pub fn extract(message: &Value, name: &str) -> Result<Value, String> {
    match message.get("stop_reason").and_then(Value::as_str) {
        Some("refusal") => return Err(format!("{name} declined this request.")),
        Some("max_tokens") => return Err("The answer was cut off (max_tokens).".into()),
        _ => {}
    }
    let text: String = message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect();
    parse_reply(&text, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_text_after_thinking_blocks() {
        let message = json!({
            "stop_reason": "end_turn",
            "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "{\"answer\":\"42\"}"}]
        });
        assert_eq!(extract(&message, "Claude").unwrap()["answer"], "42");
    }

    #[test]
    fn reports_refusals_instead_of_parsing() {
        let message = json!({"stop_reason": "refusal", "content": []});
        assert!(extract(&message, "Claude").unwrap_err().contains("declined"));
    }
}
