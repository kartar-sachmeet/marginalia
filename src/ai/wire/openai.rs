//! OpenAI Chat Completions, used for ChatGPT and for OpenRouter (which speaks
//! the same format).

use crate::ai::client::{parse_reply, HttpRequest, Part, Prompt};
use crate::ai::provider::{Provider, Settings};
use serde_json::{json, Value};

const OPENAI_URL: &str = "https://api.openai.com/v1/chat/completions";
const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
/// Structured outputs need a name for the schema; it is never shown.
const SCHEMA_NAME: &str = "reply";

fn content_part(part: &Part) -> Value {
    match part {
        Part::Text(text) => json!({ "type": "text", "text": text }),
        Part::Image(png) => json!({
            "type": "image_url",
            "image_url": { "url": format!("data:image/png;base64,{}", Part::base64_image(png)) }
        }),
    }
}

pub fn request(settings: &Settings, prompt: &Prompt) -> HttpRequest {
    let content: Vec<Value> = prompt.parts.iter().map(content_part).collect();
    let mut body = json!({
        "model": settings.model,
        "messages": [
            { "role": "system", "content": prompt.system },
            { "role": "user", "content": content }
        ],
        "response_format": {
            "type": "json_schema",
            "json_schema": { "name": SCHEMA_NAME, "strict": true, "schema": prompt.schema }
        }
    });
    let url = if settings.provider == Provider::OpenRouter {
        body["max_tokens"] = json!(settings.provider.max_output_tokens());
        // Route only to models that honour the JSON schema.
        body["provider"] = json!({ "require_parameters": true });
        OPENROUTER_URL
    } else {
        // OpenAI's reasoning models accept only this name for the output limit.
        body["max_completion_tokens"] = json!(settings.provider.max_output_tokens());
        OPENAI_URL
    };
    HttpRequest { url: url.into(), headers: vec![("authorization", format!("Bearer {}", settings.api_key))], body }
}

pub fn extract(response: &Value, name: &str) -> Result<Value, String> {
    let choice = response.pointer("/choices/0").ok_or_else(|| format!("{name} sent no answer."))?;
    if choice.get("finish_reason").and_then(Value::as_str) == Some("length") {
        return Err("The answer was cut off (max tokens).".into());
    }
    let message = choice.get("message").ok_or_else(|| format!("{name} sent no answer."))?;
    if message.get("refusal").and_then(Value::as_str).is_some_and(|r| !r.is_empty()) {
        return Err(format!("{name} declined this request."));
    }
    let text = message.get("content").and_then(Value::as_str).unwrap_or_default();
    parse_reply(text, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::client::Effort;

    fn settings(provider: Provider) -> Settings {
        Settings { provider, api_key: "k".into(), model: "m".into() }
    }

    #[test]
    fn openrouter_and_openai_differ_only_in_url_and_limits() {
        let parts = [Part::text("hi"), Part::Image(vec![1, 2, 3])];
        let prompt = Prompt { system: "s", parts: &parts, schema: json!({"type": "object"}), effort: Effort::Medium };
        let openai = request(&settings(Provider::OpenAi), &prompt);
        assert_eq!(openai.url, OPENAI_URL);
        assert!(openai.body.get("max_completion_tokens").is_some());
        assert_eq!(openai.body.pointer("/messages/1/content/1/image_url/url").and_then(Value::as_str), Some("data:image/png;base64,AQID"));
        let router = request(&settings(Provider::OpenRouter), &prompt);
        assert_eq!(router.url, OPENROUTER_URL);
        assert_eq!(router.body.pointer("/provider/require_parameters"), Some(&json!(true)));
    }

    #[test]
    fn refusals_and_answers() {
        let refused = json!({"choices": [{"finish_reason": "stop", "message": {"refusal": "no", "content": null}}]});
        assert!(extract(&refused, "ChatGPT").unwrap_err().contains("declined"));
        let answered = json!({"choices": [{"finish_reason": "stop", "message": {"content": "{\"a\": 1}"}}]});
        assert_eq!(extract(&answered, "ChatGPT").unwrap()["a"], 1);
    }
}
