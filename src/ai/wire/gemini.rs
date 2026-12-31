//! Gemini `generateContent`.

use crate::ai::client::{parse_reply, HttpRequest, Part, Prompt};
use crate::ai::provider::Settings;
use serde_json::{json, Value};

const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
/// Finish reasons meaning Gemini withheld the answer rather than finishing it.
const BLOCKED_REASONS: [&str; 5] = ["SAFETY", "RECITATION", "BLOCKLIST", "PROHIBITED_CONTENT", "SPII"];

fn part(part: &Part) -> Value {
    match part {
        Part::Text(text) => json!({ "text": text }),
        Part::Image(png) => json!({ "inlineData": { "mimeType": "image/png", "data": Part::base64_image(png) } }),
    }
}

pub fn request(settings: &Settings, prompt: &Prompt) -> HttpRequest {
    // Accept model names written either way: "gemini-x" or "models/gemini-x".
    let model = settings.model.trim_start_matches("models/");
    let body = json!({
        "systemInstruction": { "parts": [{ "text": prompt.system }] },
        "contents": [{ "role": "user", "parts": prompt.parts.iter().map(part).collect::<Vec<_>>() }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseJsonSchema": prompt.schema,
            "maxOutputTokens": settings.provider.max_output_tokens()
        }
    });
    HttpRequest { url: format!("{API_BASE}/{model}:generateContent"), headers: vec![("x-goog-api-key", settings.api_key.clone())], body }
}

pub fn extract(response: &Value, name: &str) -> Result<Value, String> {
    if response.pointer("/promptFeedback/blockReason").is_some() {
        return Err(format!("{name} declined this request."));
    }
    let candidate = response.pointer("/candidates/0").ok_or_else(|| format!("{name} sent no answer."))?;
    match candidate.get("finishReason").and_then(Value::as_str) {
        Some("MAX_TOKENS") => return Err("The answer was cut off (max tokens).".into()),
        Some(reason) if BLOCKED_REASONS.contains(&reason) => return Err(format!("{name} declined this request.")),
        _ => {}
    }
    let text: String = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    parse_reply(&text, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_thoughts_and_reports_blocks() {
        let answered = json!({"candidates": [{"finishReason": "STOP", "content": {"parts": [{"text": "thinking", "thought": true}, {"text": "{\"a\": 3}"}]}}]});
        assert_eq!(extract(&answered, "Gemini").unwrap()["a"], 3);
        let blocked = json!({"candidates": [{"finishReason": "SAFETY", "content": {"parts": []}}]});
        assert!(extract(&blocked, "Gemini").unwrap_err().contains("declined"));
    }
}
