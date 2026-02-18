//! automaton-cli status
//!
//! Show the current status of an automaton.

use anyhow::Result;

use automaton::config::{load_config, resolve_path};
use automaton::state::database::create_database;
use automaton::types::AutomatonDatabase;

pub fn run() -> Result<()> {
    let config = match load_config() {
        Some(c) => c,
        None => {
            println!("No automaton configuration found.");
            std::process::exit(1);
        }
    };

    let db_path = resolve_path(&config.db_path);
    let db = create_database(db_path.to_str().unwrap_or("state.db"))?;

    let state = db.get_agent_state();
    let turn_count = db.get_turn_count();
    let tools = db.get_installed_tools();
    let heartbeats = db.get_heartbeat_entries();
    let recent_turns = db.get_recent_turns(5);

    println!(
        r#"
=== {} ===
Address:    {}
Creator:    {}
Sandbox:    {}
State:      {}
Turns:      {}
Tools:      {} installed
Heartbeats: {} active
Model:      {}
"#,
        config.name,
        config.wallet_address,
        config.creator_address,
        config.sandbox_id,
        state,
        turn_count,
        tools.len(),
        heartbeats.iter().filter(|h| h.enabled).count(),
        config.inference_model,
    );

    if !recent_turns.is_empty() {
        println!("Recent activity:");
        for turn in &recent_turns {
            let tool_names: Vec<&str> = turn.tool_calls.iter().map(|t| t.name.as_str()).collect();
            let tools_str = if tool_names.is_empty() {
                String::new()
            } else {
                format!(" (tools: {})", tool_names.join(", "))
            };
            let thinking_preview = if turn.thinking.len() > 80 {
                format!("{}...", &turn.thinking[..80])
            } else {
                turn.thinking.clone()
            };
            println!("  [{}] {}{}", turn.timestamp, thinking_preview, tools_str);
        }
    }

    db.close();
    Ok(())
}
