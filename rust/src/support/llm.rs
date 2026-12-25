//! The stack's language model, asked one question at a time over the Messages API. Set by
//! LLM_BASE_URL, LLM_API_KEY and LLM_MODEL; with any of them missing there is none.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::support::failure::Failure;
use crate::support::http;

const TIMEOUT: u64 = 90;
const MAX_TOKENS: u32 = 2000;

pub struct Model {
    pub url: String,
    pub key: String,
    pub name: String,
}

pub fn model() -> Option<Model> {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    Some(Model { url: set("LLM_BASE_URL")?, key: set("LLM_API_KEY")?, name: set("LLM_MODEL")? })
}

impl Model {
    /// Who answers: another model, or the question put another way, starts afresh.
    pub fn asker(&self, question: &str) -> String {
        hex::encode(Sha256::digest(format!("{}\n{question}", self.name)))[..16].to_string()
    }

    /// What `read` makes of the answer, asked again once if it can't be read; None if it still
    /// can't. An error is the model not answering at all.
    pub fn ask<T>(&self, system: &str, tool: &Value, text: &str, read: impl Fn(&Value) -> Option<T>) -> Result<Option<T>, Failure> {
        for _ in 0..2 {
            if let Some(answer) = self.call(system, tool, text)?.and_then(|input| read(&input)) {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    /// What the model calls the tool with, or None if it doesn't.
    fn call(&self, system: &str, tool: &Value, text: &str) -> Result<Option<Value>, Failure> {
        let body = json!({
            "model": self.name, "max_tokens": MAX_TOKENS, "temperature": 0, "thinking": {"type": "disabled"},
            "system": system, "tools": [tool], "tool_choice": {"type": "auto"},
            "messages": [{"role": "user", "content": text}],
        });
        let url = format!("{}/v1/messages", self.url.trim_end_matches('/'));
        let headers = [("x-api-key", self.key.as_str()), ("anthropic-version", "2023-06-01")];
        let answer = http::post(&url, &headers, &body, TIMEOUT)?.json()?;
        report(&answer["usage"]);
        let blocks = answer["content"].as_array().cloned().unwrap_or_default();
        Ok(blocks.into_iter().find(|b| b["type"] == "tool_use" && b["name"] == tool["name"]).map(|mut b| b["input"].take()))
    }
}

/// Tells the dashboard what a call used, for its split by app; nothing depends on it hearing.
fn report(usage: &Value) {
    let Some(secret) = std::env::var("INTERNAL_AUTH_SECRET").ok().filter(|s| !s.is_empty()) else { return };
    let body = call(usage);
    std::thread::spawn(move || http::post("http://dashboard:8000/models/calls", &[("x-internal-auth", &secret)], &body, 5));
}

fn call(usage: &Value) -> Value {
    let count = |name: &str| usage[name].as_u64().unwrap_or(0);
    let cached = count("cache_read_input_tokens");
    json!({"app": "situation", "input": count("input_tokens") + cached, "cached": cached, "output": count("output_tokens")})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_calls_input_includes_what_was_cached() {
        let usage = json!({"input_tokens": 32, "cache_read_input_tokens": 896, "output_tokens": 3});
        assert_eq!(call(&usage), json!({"app": "situation", "input": 928, "cached": 896, "output": 3}));
        assert_eq!(call(&Value::Null)["input"], 0);
    }
}
