//! Answers from the owner's Claude, ChatGPT or Google plan. A plan has no API
//! key; it answers through its own command-line tool, on the computer. So a
//! request goes into the outbox like notes for an agent do, the agent hub runs
//! the tool (without letting it act on anything), and the answer comes back as
//! `agents/ai-replies/<id>.json`.

use crate::ai::client::{Part, Prompt, REQUEST_TIMEOUT};
use crate::ai::provider::Settings;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const REQUEST_KIND: &str = "ai";
const REPLIES_DIR: &str = "ai-replies";
/// The hub collects a request within a second; one still waiting after this has nobody to take it.
const PICKUP_TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_INTERVAL: Duration = Duration::from_millis(200);

pub fn answer(settings: &Settings, prompt: &Prompt) -> Result<Value, String> {
    let sent = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let id = format!("{}-ai", sent.as_millis());
    let request = request(settings, prompt, &id, sent.as_secs());
    let failed = |error: &dyn std::fmt::Display| format!("could not hand the question to your computer: {error}");
    let bytes = serde_json::to_vec(&request).map_err(|e| failed(&e))?;
    crate::feedback::put_json_in_outbox(&bytes, &id).map_err(|e| failed(&e))?;
    let waiting = crate::feedback::outbox_file(&id);
    let reply_file = crate::config::agents_dir().join(REPLIES_DIR).join(format!("{id}.json"));
    let reply = wait_for_reply(&waiting, &reply_file)?;
    let _ = std::fs::remove_file(&reply_file);
    extract(&reply, settings.provider.display_name())
}

fn request(settings: &Settings, prompt: &Prompt, id: &str, sent_at: u64) -> Value {
    let part = |part: &Part| match part {
        Part::Text(text) => json!({ "text": text }),
        Part::Image(png) => json!({ "png": Part::base64_image(png) }),
    };
    json!({
        "kind": REQUEST_KIND,
        "id": id,
        "service": settings.provider.id(),
        "model": settings.model,
        "effort": prompt.effort.name(),
        "system": prompt.system,
        "parts": prompt.parts.iter().map(part).collect::<Vec<_>>(),
        "schema": prompt.schema,
        "sent_at": sent_at,
    })
}

fn wait_for_reply(waiting: &Path, reply_file: &Path) -> Result<Value, String> {
    let started = Instant::now();
    while started.elapsed() < REQUEST_TIMEOUT {
        // Unpacked in place, so it may be half there; then the next look finds it whole.
        if let Some(reply) = std::fs::read(reply_file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
            return Ok(reply);
        }
        if started.elapsed() > PICKUP_TIMEOUT && waiting.exists() {
            // Taken back, so it isn't answered much later for nobody.
            let _ = std::fs::remove_file(waiting);
            return Err("Your computer can't be reached. Turn it on, or choose another AI in Settings (tap the clock).".into());
        }
        std::thread::sleep(CHECK_INTERVAL);
    }
    Err("No answer arrived in time; try again.".into())
}

fn extract(reply: &Value, name: &str) -> Result<Value, String> {
    if let Some(error) = reply.get("error").and_then(Value::as_str) {
        return Err(format!("{name}: {error}"));
    }
    reply.get("answer").cloned().ok_or_else(|| format!("{name} sent no answer."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::client::Effort;
    use crate::ai::provider::Provider;

    #[test]
    fn requests_carry_everything_the_hub_needs() {
        let parts = [Part::Image(vec![1, 2, 3]), Part::text("hi")];
        let prompt = Prompt { system: "s", parts: &parts, schema: json!({"type": "object"}), effort: Effort::High };
        let settings = Settings { provider: Provider::ClaudePlan, api_key: String::new(), model: "opus".into() };
        let request = request(&settings, &prompt, "7-ai", 7);
        assert_eq!(request["service"], "claude-plan");
        assert_eq!(request["effort"], "high");
        assert_eq!(request["parts"], json!([{"png": "AQID"}, {"text": "hi"}]));
    }

    #[test]
    fn answers_and_problems() {
        assert_eq!(extract(&json!({"answer": {"a": 1}}), "Claude").unwrap()["a"], 1);
        assert!(extract(&json!({"error": "usage limit reached"}), "Claude").unwrap_err().contains("usage limit"));
    }
}
