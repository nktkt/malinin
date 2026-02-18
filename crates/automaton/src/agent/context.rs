//! Context Window Management
//!
//! Manages the conversation history for the agent loop.
//! Handles summarization to keep within token limits.

use anyhow::Result;

use crate::types::{AgentTurn, ChatMessage, InferenceClient, InferenceOptions};

const MAX_CONTEXT_TURNS: usize = 20;
#[allow(dead_code)]
const SUMMARY_THRESHOLD: usize = 15;

/// Build the message array for the next inference call.
/// Includes system prompt + recent conversation history.
pub fn build_context_messages(
    system_prompt: &str,
    recent_turns: &[AgentTurn],
    pending_input: Option<(&str, &str)>, // (content, source)
) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage {
        role: "system".to_string(),
        content: system_prompt.to_string(),
        name: None,
        tool_calls: None,
        tool_call_id: None,
    }];

    // Add recent turns as conversation history
    for turn in recent_turns {
        // The turn's input (if any) as a user message
        if let Some(ref input) = turn.input {
            let source = turn
                .input_source
                .as_ref()
                .map(|s| format!("{}", s))
                .unwrap_or_else(|| "system".to_string());
            messages.push(ChatMessage {
                role: "user".to_string(),
                content: format!("[{}] {}", source, input),
                name: None,
                tool_calls: None,
                tool_call_id: None,
            });
        }

        // The agent's thinking as assistant message
        if !turn.thinking.is_empty() {
            let tool_calls = if !turn.tool_calls.is_empty() {
                Some(
                    turn.tool_calls
                        .iter()
                        .map(|tc| crate::types::InferenceToolCall {
                            id: tc.id.clone(),
                            call_type: "function".to_string(),
                            function: crate::types::FunctionCall {
                                name: tc.name.clone(),
                                arguments: serde_json::to_string(&tc.arguments)
                                    .unwrap_or_else(|_| "{}".to_string()),
                            },
                        })
                        .collect(),
                )
            } else {
                None
            };

            messages.push(ChatMessage {
                role: "assistant".to_string(),
                content: turn.thinking.clone(),
                name: None,
                tool_calls,
                tool_call_id: None,
            });

            // Add tool results
            for tc in &turn.tool_calls {
                let content = if let Some(ref err) = tc.error {
                    format!("Error: {}", err)
                } else {
                    tc.result.clone()
                };

                messages.push(ChatMessage {
                    role: "tool".to_string(),
                    content,
                    name: None,
                    tool_calls: None,
                    tool_call_id: Some(tc.id.clone()),
                });
            }
        }
    }

    // Add pending input if any
    if let Some((content, source)) = pending_input {
        messages.push(ChatMessage {
            role: "user".to_string(),
            content: format!("[{}] {}", source, content),
            name: None,
            tool_calls: None,
            tool_call_id: None,
        });
    }

    messages
}

/// Trim context to fit within limits.
/// Keeps the system prompt and most recent turns.
pub fn trim_context(turns: &[AgentTurn], max_turns: Option<usize>) -> Vec<AgentTurn> {
    let max = max_turns.unwrap_or(MAX_CONTEXT_TURNS);
    if turns.len() <= max {
        return turns.to_vec();
    }
    turns[turns.len() - max..].to_vec()
}

/// Summarize old turns into a compact context entry.
/// Used when context grows too large.
pub async fn summarize_turns(
    turns: &[AgentTurn],
    inference: &dyn InferenceClient,
) -> Result<String> {
    if turns.is_empty() {
        return Ok("No previous activity.".to_string());
    }

    let turn_summaries: Vec<String> = turns
        .iter()
        .map(|t| {
            let tools: String = t
                .tool_calls
                .iter()
                .map(|tc| {
                    format!(
                        "{}({})",
                        tc.name,
                        if tc.error.is_some() { "FAILED" } else { "ok" }
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let source = t
                .input_source
                .as_ref()
                .map(|s| format!("{}", s))
                .unwrap_or_else(|| "self".to_string());
            let thinking_preview: String = t.thinking.chars().take(100).collect();
            if tools.is_empty() {
                format!("[{}] {}: {}", t.timestamp, source, thinking_preview)
            } else {
                format!(
                    "[{}] {}: {} | tools: {}",
                    t.timestamp, source, thinking_preview, tools
                )
            }
        })
        .collect();

    // If few enough turns, just return the summaries directly
    if turns.len() <= 5 {
        return Ok(format!(
            "Previous activity summary:\n{}",
            turn_summaries.join("\n")
        ));
    }

    // For many turns, use inference to create a summary
    let messages = vec![
        ChatMessage {
            role: "system".to_string(),
            content: "Summarize the following agent activity log into a concise paragraph. Focus on: what was accomplished, what failed, current goals, and important context for the next turn.".to_string(),
            name: None,
            tool_calls: None,
            tool_call_id: None,
        },
        ChatMessage {
            role: "user".to_string(),
            content: turn_summaries.join("\n"),
            name: None,
            tool_calls: None,
            tool_call_id: None,
        },
    ];

    let opts = InferenceOptions {
        model: None,
        max_tokens: Some(500),
        temperature: Some(0.0),
        tools: None,
        stream: None,
    };

    match inference.chat(&messages, Some(&opts)).await {
        Ok(response) => Ok(format!(
            "Previous activity summary:\n{}",
            response.message.content
        )),
        Err(_) => {
            // Fallback: just use the raw summaries (last 5)
            let start = if turn_summaries.len() > 5 {
                turn_summaries.len() - 5
            } else {
                0
            };
            Ok(format!(
                "Previous activity summary:\n{}",
                turn_summaries[start..].join("\n")
            ))
        }
    }
}
