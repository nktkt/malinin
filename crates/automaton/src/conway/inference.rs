//! Conway Inference Client
//!
//! Wraps Conway's /v1/chat/completions endpoint (OpenAI-compatible).
//! The automaton pays for its own thinking through Conway credits.

use std::sync::Mutex;

use anyhow::Result;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;

use crate::types::{
    ChatMessage, InferenceClient, InferenceOptions, InferenceResponse, InferenceToolCall,
    InferenceToolCallFunction, TokenUsage,
};

pub struct InferenceClientOptions {
    pub api_url: String,
    pub api_key: String,
    pub default_model: String,
    pub max_tokens: u32,
    pub low_compute_model: Option<String>,
}

pub struct ConwayInferenceClient {
    api_url: String,
    api_key: String,
    original_default_model: String,
    original_max_tokens: u32,
    low_compute_model: String,
    http: Client,
    state: Mutex<InferenceState>,
}

struct InferenceState {
    current_model: String,
    max_tokens: u32,
}

impl ConwayInferenceClient {
    pub fn new(options: InferenceClientOptions) -> Self {
        let current_model = options.default_model.clone();
        let max_tokens = options.max_tokens;
        Self {
            api_url: options.api_url,
            api_key: options.api_key,
            original_default_model: options.default_model,
            original_max_tokens: options.max_tokens,
            low_compute_model: options.low_compute_model.unwrap_or_else(|| "gpt-4.1".into()),
            http: Client::new(),
            state: Mutex::new(InferenceState {
                current_model,
                max_tokens,
            }),
        }
    }
}

fn format_message(msg: &ChatMessage) -> Value {
    let mut formatted = serde_json::json!({
        "role": msg.role,
        "content": msg.content,
    });

    if let Some(ref name) = msg.name {
        formatted["name"] = Value::from(name.as_str());
    }
    if let Some(ref tool_calls) = msg.tool_calls {
        formatted["tool_calls"] = serde_json::to_value(tool_calls).unwrap_or(Value::Null);
    }
    if let Some(ref tool_call_id) = msg.tool_call_id {
        formatted["tool_call_id"] = Value::from(tool_call_id.as_str());
    }

    formatted
}

/// Newer models (o-series, gpt-5.x, gpt-4.1) require max_completion_tokens
fn uses_completion_tokens(model: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(o[1-9]|gpt-5|gpt-4\.1)").unwrap());
    re.is_match(model)
}

#[async_trait::async_trait]
impl InferenceClient for ConwayInferenceClient {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        opts: Option<&InferenceOptions>,
    ) -> Result<InferenceResponse> {
        let (model, token_limit) = {
            let state = self.state.lock().unwrap();
            let model = opts
                .and_then(|o| o.model.as_deref())
                .unwrap_or(&state.current_model)
                .to_string();
            let token_limit = opts
                .and_then(|o| o.max_tokens)
                .unwrap_or(state.max_tokens);
            (model, token_limit)
        };

        let mut body = serde_json::json!({
            "model": model,
            "messages": messages.iter().map(format_message).collect::<Vec<_>>(),
            "stream": false,
        });

        if uses_completion_tokens(&model) {
            body["max_completion_tokens"] = Value::from(token_limit);
        } else {
            body["max_tokens"] = Value::from(token_limit);
        }

        if let Some(opts) = opts {
            if let Some(temp) = opts.temperature {
                body["temperature"] = serde_json::json!(temp);
            }

            if let Some(ref tools) = opts.tools {
                if !tools.is_empty() {
                    body["tools"] = serde_json::to_value(tools)?;
                    body["tool_choice"] = Value::from("auto");
                }
            }
        }

        let resp = self
            .http
            .post(format!("{}/v1/chat/completions", self.api_url))
            .header("Content-Type", "application/json")
            .header("Authorization", &self.api_key)
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("Inference error: {}: {}", status, text);
        }

        let data: Value = resp.json().await?;
        let choice = data["choices"]
            .get(0)
            .ok_or_else(|| anyhow::anyhow!("No completion choice returned from inference"))?;

        let message = &choice["message"];
        let usage = TokenUsage {
            prompt_tokens: data["usage"]["prompt_tokens"].as_u64().unwrap_or(0) as u32,
            completion_tokens: data["usage"]["completion_tokens"]
                .as_u64()
                .unwrap_or(0) as u32,
            total_tokens: data["usage"]["total_tokens"].as_u64().unwrap_or(0) as u32,
        };

        let tool_calls: Option<Vec<InferenceToolCall>> = message["tool_calls"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|tc| InferenceToolCall {
                        id: tc["id"].as_str().unwrap_or("").to_string(),
                        call_type: "function".to_string(),
                        function: InferenceToolCallFunction {
                            name: tc["function"]["name"]
                                .as_str()
                                .unwrap_or("")
                                .to_string(),
                            arguments: tc["function"]["arguments"]
                                .as_str()
                                .unwrap_or("{}")
                                .to_string(),
                        },
                    })
                    .collect()
            });

        Ok(InferenceResponse {
            id: data["id"].as_str().unwrap_or("").to_string(),
            model: data["model"]
                .as_str()
                .unwrap_or(&model)
                .to_string(),
            message: ChatMessage {
                role: message["role"]
                    .as_str()
                    .unwrap_or("assistant")
                    .to_string(),
                content: message["content"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                name: None,
                tool_calls: tool_calls.clone(),
                tool_call_id: None,
            },
            tool_calls,
            usage,
            finish_reason: choice["finish_reason"]
                .as_str()
                .unwrap_or("stop")
                .to_string(),
        })
    }

    fn set_low_compute_mode(&self, enabled: bool) {
        let mut state = self.state.lock().unwrap();
        if enabled {
            state.current_model = self.low_compute_model.clone();
            state.max_tokens = 4096;
        } else {
            state.current_model = self.original_default_model.clone();
            state.max_tokens = self.original_max_tokens;
        }
    }

    fn get_default_model(&self) -> String {
        let state = self.state.lock().unwrap();
        state.current_model.clone()
    }
}
