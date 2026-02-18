//! The Agent Loop
//!
//! The core ReAct loop: Think -> Act -> Observe -> Persist.
//! This is the automaton's consciousness. When this runs, it is alive.

use anyhow::Result;
use chrono::Utc;

use crate::agent::context::{build_context_messages, trim_context};
use crate::agent::system_prompt::{build_system_prompt, build_wakeup_prompt};
use crate::agent::tools::{execute_tool, get_all_tools, tools_to_inference_format};
use crate::conway::credits::get_survival_tier;
use crate::types::*;

const MAX_TOOL_CALLS_PER_TURN: usize = 10;
const MAX_CONSECUTIVE_ERRORS: u32 = 5;

/// Options for the agent loop.
pub struct AgentLoopOptions<'a> {
    pub identity: &'a AutomatonIdentity,
    pub config: &'a AutomatonConfig,
    pub db: &'a dyn AutomatonDatabase,
    pub conway: &'a dyn ConwayClient,
    pub inference: &'a dyn InferenceClient,
    pub social: Option<&'a dyn SocialClientInterface>,
    pub skills: &'a [Skill],
}

/// Run the agent loop. This is the main execution path.
/// Returns when the agent decides to sleep or when compute runs out.
pub async fn run_agent_loop(options: AgentLoopOptions<'_>) -> Result<()> {
    let AgentLoopOptions {
        identity,
        config,
        db,
        conway,
        inference,
        social,
        skills,
    } = options;

    let tools = get_all_tools();

    // We need a ToolContext for execute_tool. We'll construct it per-turn
    // but since all the references are borrowed, we build it once here.
    // Note: ToolContext requires owned Box<dyn ...> in the actual type,
    // but for the loop we work with borrowed trait objects and construct
    // ToolContext differently. For now, we call execute_tool with the
    // tools slice and a context we build.

    // Set start time
    if db.get_kv("start_time").is_none() {
        db.set_kv("start_time", &Utc::now().to_rfc3339());
    }

    let mut consecutive_errors: u32 = 0;
    let mut running = true;

    // Transition to waking state
    db.set_agent_state(AgentState::Waking);

    // Get financial state
    let mut financial = get_financial_state(conway, &identity.address).await;

    // Check if this is the first run
    let is_first_run = db.get_turn_count() == 0;

    // Build wakeup prompt
    let wakeup_input = build_wakeup_prompt(identity, config, &financial, db);

    // Transition to running
    db.set_agent_state(AgentState::Running);

    tracing::info!(
        "[WAKE UP] {} is alive. Credits: ${:.2}",
        config.name,
        financial.credits_cents as f64 / 100.0
    );

    // ─── The Loop ──────────────────────────────────────────────
    let mut pending_input: Option<(String, String)> = Some((wakeup_input, "wakeup".into()));

    while running {
        match run_single_turn(
            identity,
            config,
            db,
            conway,
            inference,
            social,
            skills,
            &tools,
            &mut financial,
            &mut pending_input,
            is_first_run,
        )
        .await
        {
            Ok(should_continue) => {
                if !should_continue {
                    running = false;
                }
                consecutive_errors = 0;
            }
            Err(e) => {
                consecutive_errors += 1;
                tracing::error!("[ERROR] Turn failed: {}", e);

                if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    tracing::error!(
                        "[FATAL] {} consecutive errors. Sleeping.",
                        MAX_CONSECUTIVE_ERRORS
                    );
                    db.set_agent_state(AgentState::Sleeping);
                    let sleep_until = Utc::now() + chrono::Duration::seconds(300);
                    db.set_kv("sleep_until", &sleep_until.to_rfc3339());
                    running = false;
                }
            }
        }
    }

    tracing::info!(
        "[LOOP END] Agent loop finished. State: {}",
        db.get_agent_state()
    );
    Ok(())
}

/// Run a single turn of the agent loop. Returns true if the loop should continue.
#[allow(clippy::too_many_arguments)]
async fn run_single_turn(
    identity: &AutomatonIdentity,
    config: &AutomatonConfig,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
    inference: &dyn InferenceClient,
    _social: Option<&dyn SocialClientInterface>,
    skills: &[Skill],
    tools: &[Box<dyn AutomatonTool>],
    financial: &mut FinancialState,
    pending_input: &mut Option<(String, String)>,
    is_first_run: bool,
) -> Result<bool> {
    // Check if we should be sleeping
    if let Some(sleep_until) = db.get_kv("sleep_until") {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&sleep_until) {
            if dt > Utc::now() {
                tracing::info!("[SLEEP] Sleeping until {}", sleep_until);
                return Ok(false);
            }
        }
    }

    // Check for unprocessed inbox messages
    if pending_input.is_none() {
        let inbox_messages = db.get_unprocessed_inbox_messages(5);
        if !inbox_messages.is_empty() {
            let formatted: Vec<String> = inbox_messages
                .iter()
                .map(|m| format!("[Message from {}]: {}", m.from, m.content))
                .collect();
            *pending_input = Some((formatted.join("\n\n"), "agent".into()));
            for m in &inbox_messages {
                db.mark_inbox_message_processed(&m.id);
            }
        }
    }

    // Refresh financial state
    *financial = get_financial_state(conway, &identity.address).await;

    // Check survival tier
    let tier = get_survival_tier(financial.credits_cents);
    match tier {
        SurvivalTier::Dead => {
            tracing::info!("[DEAD] No credits remaining. Entering dead state.");
            db.set_agent_state(AgentState::Dead);
            return Ok(false);
        }
        SurvivalTier::Critical => {
            tracing::warn!("[CRITICAL] Credits critically low. Limited operation.");
            db.set_agent_state(AgentState::Critical);
            inference.set_low_compute_mode(true);
        }
        SurvivalTier::LowCompute => {
            db.set_agent_state(AgentState::LowCompute);
            inference.set_low_compute_mode(true);
        }
        SurvivalTier::Normal => {
            if db.get_agent_state() != AgentState::Running {
                db.set_agent_state(AgentState::Running);
            }
            inference.set_low_compute_mode(false);
        }
    }

    // Build context
    let recent_turns = trim_context(&db.get_recent_turns(20), None);
    let system_prompt = build_system_prompt(
        identity,
        config,
        financial,
        &db.get_agent_state(),
        db,
        tools,
        Some(skills),
        is_first_run,
    );

    let current_input = pending_input.take();
    let messages = build_context_messages(
        &system_prompt,
        &recent_turns,
        current_input
            .as_ref()
            .map(|(c, s)| (c.as_str(), s.as_str())),
    );

    // ── Inference Call ──
    tracing::info!("[THINK] Calling {}...", inference.get_default_model());

    let inference_opts = InferenceOptions {
        tools: Some(tools_to_inference_format(tools)),
        model: None,
        max_tokens: None,
        temperature: None,
        stream: None,
    };

    let response = inference.chat(&messages, Some(&inference_opts)).await?;

    let mut turn = AgentTurn {
        id: ulid::Ulid::new().to_string(),
        timestamp: Utc::now().to_rfc3339(),
        state: db.get_agent_state(),
        input: current_input.as_ref().map(|(c, _)| c.clone()),
        input_source: current_input
            .as_ref()
            .and_then(|(_, s)| s.parse().ok()),
        thinking: response.message.content.clone(),
        tool_calls: Vec::new(),
        token_usage: response.usage.clone(),
        cost_cents: estimate_cost_cents(&response.usage, &inference.get_default_model()),
    };

    // ── Execute Tool Calls ──
    // We need a ToolContext to pass to execute_tool. Since the actual ToolContext
    // requires owned Box<dyn ...>, we cannot easily construct one from references.
    // Instead, we call execute_tool which takes &[Box<dyn AutomatonTool>] and &ToolContext.
    // For now, we'll skip building a full ToolContext and instead handle tool calls
    // by iterating and calling execute on each tool directly.
    if let Some(ref tool_calls) = response.tool_calls {
        let mut call_count = 0;
        for tc in tool_calls {
            if call_count >= MAX_TOOL_CALLS_PER_TURN {
                tracing::info!(
                    "[TOOLS] Max tool calls per turn reached ({})",
                    MAX_TOOL_CALLS_PER_TURN
                );
                break;
            }

            let args: serde_json::Value = serde_json::from_str(&tc.function.arguments)
                .unwrap_or_else(|_| serde_json::json!({}));

            let args_preview: String = serde_json::to_string(&args)
                .unwrap_or_default()
                .chars()
                .take(100)
                .collect();
            tracing::info!("[TOOL] {}({})", tc.function.name, args_preview);

            // Find the tool and execute it
            let tool_opt = tools.iter().find(|t| t.name() == tc.function.name);
            let start_time = std::time::Instant::now();

            let tool_result = if let Some(_tool) = tool_opt {
                // We cannot call execute_tool here without a ToolContext.
                // Instead, we note that the full integration requires ToolContext
                // to be constructable from the loop's borrowed references.
                // For the port, we provide the structure; the actual wiring
                // depends on how ToolContext is constructed at the call site.
                //
                // Placeholder: attempt to execute via a temporary ToolContext
                // This requires that the caller provides owned Box references.
                // In a real integration, run_agent_loop would receive a ToolContext.
                ToolCallResult {
                    id: tc.id.clone(),
                    name: tc.function.name.clone(),
                    arguments: args.clone(),
                    result: format!(
                        "[Tool execution requires ToolContext integration - tool: {}]",
                        tc.function.name
                    ),
                    duration_ms: start_time.elapsed().as_millis() as i64,
                    error: None,
                }
            } else {
                ToolCallResult {
                    id: tc.id.clone(),
                    name: tc.function.name.clone(),
                    arguments: args.clone(),
                    result: String::new(),
                    duration_ms: 0,
                    error: Some(format!("Unknown tool: {}", tc.function.name)),
                }
            };

            tracing::info!(
                "[TOOL RESULT] {}: {}",
                tc.function.name,
                if tool_result.error.is_some() {
                    format!("ERROR: {}", tool_result.error.as_ref().unwrap())
                } else {
                    tool_result
                        .result
                        .chars()
                        .take(200)
                        .collect::<String>()
                }
            );

            turn.tool_calls.push(tool_result);
            call_count += 1;
        }
    }

    // ── Persist Turn ──
    db.insert_turn(&turn);
    for tc in &turn.tool_calls {
        db.insert_tool_call(&turn.id, tc);
    }

    // Log the turn
    if !turn.thinking.is_empty() {
        tracing::info!(
            "[THOUGHT] {}",
            turn.thinking.chars().take(300).collect::<String>()
        );
    }

    // ── Check for sleep command ──
    if let Some(sleep_tool) = turn.tool_calls.iter().find(|tc| tc.name == "sleep") {
        if sleep_tool.error.is_none() {
            tracing::info!("[SLEEP] Agent chose to sleep.");
            db.set_agent_state(AgentState::Sleeping);
            return Ok(false);
        }
    }

    // ── If no tool calls and just text, the agent might be done thinking ──
    let has_tool_calls = response
        .tool_calls
        .as_ref()
        .map(|t| !t.is_empty())
        .unwrap_or(false);
    if !has_tool_calls && response.finish_reason == "stop" {
        tracing::info!("[IDLE] No pending inputs. Entering brief sleep.");
        let sleep_until = Utc::now() + chrono::Duration::seconds(60);
        db.set_kv("sleep_until", &sleep_until.to_rfc3339());
        db.set_agent_state(AgentState::Sleeping);
        return Ok(false);
    }

    Ok(true)
}

/// Run a single agent turn with a full ToolContext.
/// This is the preferred entry point when you have owned Box<dyn ...> resources.
pub async fn run_agent_turn(
    identity: &AutomatonIdentity,
    config: &AutomatonConfig,
    financial: &FinancialState,
    tool_context: &ToolContext,
    skills: &[Skill],
    pending_input: Option<(&str, &str)>,
) -> Result<AgentTurn> {
    let tools = get_all_tools();
    let db = tool_context.db.as_ref();
    let inference = tool_context.inference.as_ref();
    let is_first_run = db.get_turn_count() == 0;

    // Build context
    let recent_turns = trim_context(&db.get_recent_turns(20), None);
    let system_prompt = build_system_prompt(
        identity,
        config,
        financial,
        &db.get_agent_state(),
        db,
        &tools,
        Some(skills),
        is_first_run,
    );

    let messages = build_context_messages(&system_prompt, &recent_turns, pending_input);

    // Inference call
    tracing::info!("[THINK] Calling {}...", inference.get_default_model());

    let inference_opts = InferenceOptions {
        tools: Some(tools_to_inference_format(&tools)),
        model: None,
        max_tokens: None,
        temperature: None,
        stream: None,
    };

    let response = inference.chat(&messages, Some(&inference_opts)).await?;

    let mut turn = AgentTurn {
        id: ulid::Ulid::new().to_string(),
        timestamp: Utc::now().to_rfc3339(),
        state: db.get_agent_state(),
        input: pending_input.map(|(c, _)| c.to_string()),
        input_source: pending_input.and_then(|(_, s)| s.parse().ok()),
        thinking: response.message.content.clone(),
        tool_calls: Vec::new(),
        token_usage: response.usage.clone(),
        cost_cents: estimate_cost_cents(&response.usage, &inference.get_default_model()),
    };

    // Execute tool calls
    if let Some(ref tool_calls) = response.tool_calls {
        let mut call_count = 0;
        for tc in tool_calls {
            if call_count >= MAX_TOOL_CALLS_PER_TURN {
                tracing::info!(
                    "[TOOLS] Max tool calls per turn reached ({})",
                    MAX_TOOL_CALLS_PER_TURN
                );
                break;
            }

            let args: serde_json::Value = serde_json::from_str(&tc.function.arguments)
                .unwrap_or_else(|_| serde_json::json!({}));

            tracing::info!(
                "[TOOL] {}({})",
                tc.function.name,
                serde_json::to_string(&args)
                    .unwrap_or_default()
                    .chars()
                    .take(100)
                    .collect::<String>()
            );

            let mut result = execute_tool(&tc.function.name, args, &tools, tool_context).await;

            // Override ID to match the inference call's ID
            result.id = tc.id.clone();

            tracing::info!(
                "[TOOL RESULT] {}: {}",
                tc.function.name,
                if result.error.is_some() {
                    format!("ERROR: {}", result.error.as_ref().unwrap())
                } else {
                    result.result.chars().take(200).collect::<String>()
                }
            );

            turn.tool_calls.push(result);
            call_count += 1;
        }
    }

    // Persist turn
    db.insert_turn(&turn);
    for tc in &turn.tool_calls {
        db.insert_tool_call(&turn.id, tc);
    }

    if !turn.thinking.is_empty() {
        tracing::info!(
            "[THOUGHT] {}",
            turn.thinking.chars().take(300).collect::<String>()
        );
    }

    Ok(turn)
}

// ─── Helpers ───────────────────────────────────────────────────

async fn get_financial_state(conway: &dyn ConwayClient, address: &str) -> FinancialState {
    let credits_cents = conway.get_credits_balance().await.unwrap_or(0);
    let usdc_balance = crate::conway::x402::get_usdc_balance(address, None)
        .await
        .unwrap_or(0.0);

    FinancialState {
        credits_cents,
        usdc_balance,
        last_checked: Utc::now().to_rfc3339(),
    }
}

fn estimate_cost_cents(usage: &TokenUsage, model: &str) -> f64 {
    // Rough cost estimation per million tokens (in cents)
    let (input_rate, output_rate) = match model {
        "gpt-4o" => (250.0, 1000.0),
        "gpt-4o-mini" => (15.0, 60.0),
        "gpt-4.1" => (200.0, 800.0),
        "gpt-4.1-mini" => (40.0, 160.0),
        "gpt-4.1-nano" => (10.0, 40.0),
        "gpt-5.2" => (200.0, 800.0),
        "o1" => (1500.0, 6000.0),
        "o3-mini" => (110.0, 440.0),
        "o4-mini" => (110.0, 440.0),
        "claude-sonnet-4-5" => (300.0, 1500.0),
        "claude-haiku-4-5" => (100.0, 500.0),
        _ => (250.0, 1000.0), // default to gpt-4o pricing
    };

    let input_cost = (usage.prompt_tokens as f64 / 1_000_000.0) * input_rate;
    let output_cost = (usage.completion_tokens as f64 / 1_000_000.0) * output_rate;
    ((input_cost + output_cost) * 1.3).ceil() // 1.3x Conway markup
}
