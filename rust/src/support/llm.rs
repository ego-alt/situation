//! The stack's language model, asked one question at a time over the Messages API. Set by
//! LLM_BASE_URL, LLM_API_KEY and LLM_MODEL; with any of them missing there is none.

use serde_json::{Value, json};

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
    /// What the model calls the tool with, or None if it doesn't.
    pub fn call(&self, system: &str, tool: &Value, text: &str) -> Result<Option<Value>, Failure> {
        let body = json!({
            "model": self.name, "max_tokens": MAX_TOKENS, "temperature": 0, "thinking": {"type": "disabled"},
            "system": system, "tools": [tool], "tool_choice": {"type": "auto"},
            "messages": [{"role": "user", "content": text}],
        });
        let url = format!("{}/v1/messages", self.url.trim_end_matches('/'));
        let headers = [("x-api-key", self.key.as_str()), ("anthropic-version", "2023-06-01")];
        let answer = http::post(&url, &headers, &body, TIMEOUT)?.json()?;
        let blocks = answer["content"].as_array().cloned().unwrap_or_default();
        Ok(blocks.into_iter().find(|b| b["type"] == "tool_use" && b["name"] == tool["name"]).map(|mut b| b["input"].take()))
    }
}
