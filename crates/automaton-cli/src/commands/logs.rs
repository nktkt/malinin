//! automaton-cli logs
//!
//! View the automaton's turn log.

use anyhow::Result;

use automaton::config::{load_config, resolve_path};
use automaton::state::database::create_database;
use automaton::types::AutomatonDatabase;

pub fn run(limit: u32) -> Result<()> {
    let config = match load_config() {
        Some(c) => c,
        None => {
            println!("No automaton configuration found.");
            std::process::exit(1);
        }
    };

    let db_path = resolve_path(&config.db_path);
    let db = create_database(db_path.to_str().unwrap_or("state.db"))?;

    let turns = db.get_recent_turns(limit);

    if turns.is_empty() {
        println!("No turns recorded yet.");
    } else {
        for turn in &turns {
            println!(
                "\n--- Turn {} [{}] state:{} ---",
                turn.id, turn.timestamp, turn.state
            );
            if let Some(ref input) = turn.input {
                let source = turn
                    .input_source
                    .as_ref()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "unknown".into());
                let preview = if input.len() > 200 {
                    &input[..200]
                } else {
                    input
                };
                println!("Input ({}): {}", source, preview);
            }
            let thinking_preview = if turn.thinking.len() > 500 {
                &turn.thinking[..500]
            } else {
                &turn.thinking
            };
            println!("Thinking: {}", thinking_preview);
            if !turn.tool_calls.is_empty() {
                println!("Tools:");
                for tc in &turn.tool_calls {
                    let result_preview = if let Some(ref err) = tc.error {
                        format!("ERROR: {}", err)
                    } else if tc.result.len() > 100 {
                        format!("{}...", &tc.result[..100])
                    } else {
                        tc.result.clone()
                    };
                    println!("  {}: {}", tc.name, result_preview);
                }
            }
            println!(
                "Tokens: {} | Cost: ${:.4}",
                turn.token_usage.total_tokens,
                turn.cost_cents / 100.0
            );
        }
    }

    db.close();
    Ok(())
}
