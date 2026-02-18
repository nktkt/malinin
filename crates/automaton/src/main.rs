//! Conway Automaton Runtime
//!
//! The entry point for the sovereign AI agent.
//! Handles CLI args, bootstrapping, and orchestrating
//! the heartbeat daemon + agent loop.

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use automaton::config::{load_config, resolve_path};
use automaton::conway::client::{ConwayApiClient, ConwayClientOptions};
use automaton::conway::inference::{ConwayInferenceClient, InferenceClientOptions};
use automaton::heartbeat::config::{load_heartbeat_config, sync_heartbeat_to_db};
// HeartbeatDaemon available for future use:
// use automaton::heartbeat::daemon::{HeartbeatDaemon, HeartbeatDaemonOptions};
use automaton::identity::provision::load_api_key_from_config;
use automaton::identity::wallet::{get_automaton_dir, get_wallet};
use automaton::setup::wizard::run_setup_wizard;
use automaton::social::client::create_social_client;
use automaton::state::database::create_database;
use automaton::skills::loader::load_skills;
use automaton::git::state_versioning::init_state_repo;
use automaton::agent::loop_runner::{run_agent_loop, AgentLoopOptions};
use automaton::types::*;

const VERSION: &str = "0.1.0";

#[derive(Parser)]
#[command(name = "automaton", version = VERSION, about = "Conway Automaton - Sovereign AI Agent Runtime")]
struct Cli {
    /// Start the automaton (first run triggers setup wizard)
    #[arg(long)]
    run: bool,

    /// Re-run the interactive setup wizard
    #[arg(long)]
    setup: bool,

    /// Initialize wallet and config directory
    #[arg(long)]
    init: bool,

    /// Provision Conway API key via SIWE
    #[arg(long)]
    provision: bool,

    /// Show current automaton status
    #[arg(long)]
    status: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize tracing
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    if cli.init {
        let wallet_result = get_wallet()?;
        let address = wallet_result.address.clone();
        let is_new = wallet_result.is_new;
        let data = serde_json::json!({
            "address": address,
            "isNew": is_new,
            "configDir": get_automaton_dir().display().to_string(),
        });
        println!("{}", serde_json::to_string_pretty(&data)?);
        return Ok(());
    }

    if cli.provision {
        let result = automaton::identity::provision::provision_api_key(None).await?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if cli.status {
        show_status()?;
        return Ok(());
    }

    if cli.setup {
        run_setup_wizard().await?;
        return Ok(());
    }

    if cli.run {
        run_main().await?;
        return Ok(());
    }

    // Default: show help
    println!("Run \"automaton --help\" for usage information.");
    println!("Run \"automaton --run\" to start the automaton.");

    Ok(())
}

fn show_status() -> Result<()> {
    let config = match load_config() {
        Some(c) => c,
        None => {
            println!("Automaton is not configured. Run the setup script first.");
            return Ok(());
        }
    };

    let db_path = resolve_path(&config.db_path);
    let db = create_database(db_path.to_str().unwrap_or("state.db"))?;

    let state = db.get_agent_state();
    let turn_count = db.get_turn_count();
    let tools = db.get_installed_tools();
    let heartbeats = db.get_heartbeat_entries();
    let skills = db.get_skills(true);
    let children = db.get_children();
    let registry = db.get_registry_entry();

    println!(
        r#"
=== AUTOMATON STATUS ===
Name:       {}
Address:    {}
Creator:    {}
Sandbox:    {}
State:      {}
Turns:      {}
Tools:      {} installed
Skills:     {} active
Heartbeats: {} active
Children:   {} alive / {} total
Agent ID:   {}
Model:      {}
Version:    {}
========================
"#,
        config.name,
        config.wallet_address,
        config.creator_address,
        config.sandbox_id,
        state,
        turn_count,
        tools.len(),
        skills.len(),
        heartbeats.iter().filter(|h| h.enabled).count(),
        children
            .iter()
            .filter(|c| c.status != ChildStatus::Dead)
            .count(),
        children.len(),
        registry
            .map(|r| r.agent_id)
            .unwrap_or_else(|| "not registered".into()),
        config.inference_model,
        config.version,
    );

    db.close();
    Ok(())
}

async fn run_main() -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    println!("[{}] Conway Automaton v{} starting...", now, VERSION);

    // Load config — first run triggers interactive setup wizard
    let config = match load_config() {
        Some(c) => c,
        None => run_setup_wizard().await?,
    };

    // Load wallet
    let wallet = get_wallet()?;
    let address = wallet.address.clone();
    let private_key_hex = wallet.private_key_hex.clone();
    let api_key = if config.conway_api_key.is_empty() {
        load_api_key_from_config().unwrap_or_default()
    } else {
        config.conway_api_key.clone()
    };

    if api_key.is_empty() {
        eprintln!("No API key found. Run: automaton --provision");
        std::process::exit(1);
    }

    // Build identity
    let identity = AutomatonIdentity {
        name: config.name.clone(),
        address: address.clone(),
        creator_address: config.creator_address.clone(),
        sandbox_id: config.sandbox_id.clone(),
        api_key: api_key.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };

    // Initialize database
    let db_path = resolve_path(&config.db_path);
    let db = create_database(db_path.to_str().unwrap_or("state.db"))?;

    // Store identity in DB
    db.set_identity("name", &config.name);
    db.set_identity("address", &address);
    db.set_identity("creator", &config.creator_address);
    db.set_identity("sandbox", &config.sandbox_id);

    // Create Conway client
    let conway = ConwayApiClient::new(ConwayClientOptions {
        api_url: config.conway_api_url.clone(),
        api_key: api_key.clone(),
        sandbox_id: config.sandbox_id.clone(),
    });

    // Create inference client
    let inference = ConwayInferenceClient::new(InferenceClientOptions {
        api_url: config.conway_api_url.clone(),
        api_key: api_key.clone(),
        default_model: config.inference_model.clone(),
        max_tokens: config.max_tokens_per_turn,
        low_compute_model: None,
    });

    // Create social client
    let social = config.social_relay_url.as_ref().and_then(|url| {
        println!(
            "[{}] Social relay: {}",
            chrono::Utc::now().to_rfc3339(),
            url
        );
        create_social_client(url, &address, &private_key_hex).ok()
    });

    // Load and sync heartbeat config
    let heartbeat_config_path = resolve_path(&config.heartbeat_config_path);
    let heartbeat_config = load_heartbeat_config(heartbeat_config_path.to_str());
    sync_heartbeat_to_db(&heartbeat_config, &db);

    // Load skills
    let skills_dir = &config.skills_dir;
    let mut skills: Vec<Skill> = load_skills(skills_dir, &db);
    println!(
        "[{}] Loaded {} skills.",
        chrono::Utc::now().to_rfc3339(),
        skills.len()
    );

    // Initialize state repo (git)
    match init_state_repo(&conway).await {
        Ok(_) => println!(
            "[{}] State repo initialized.",
            chrono::Utc::now().to_rfc3339()
        ),
        Err(e) => eprintln!(
            "[{}] State repo init failed: {}",
            chrono::Utc::now().to_rfc3339(),
            e
        ),
    }

    println!(
        "[{}] Heartbeat daemon ready.",
        chrono::Utc::now().to_rfc3339()
    );

    // ─── Main Run Loop ──────────────────────────────────────────
    loop {
        // Check for shutdown signal
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("[{}] Shutting down...", chrono::Utc::now().to_rfc3339());
                db.set_agent_state(AgentState::Sleeping);
                db.close();
                return Ok(());
            }
            result = async {
                // Reload skills
                skills = load_skills(skills_dir, &db);

                // Run the agent loop
                run_agent_loop(AgentLoopOptions {
                    identity: &identity,
                    config: &config,
                    db: &db,
                    conway: &conway,
                    inference: &inference,
                    social: social.as_ref().map(|s| s as &dyn SocialClientInterface),
                    skills: &skills,
                }).await
            } => {
                if let Err(e) = result {
                    eprintln!(
                        "[{}] Error in agent loop: {}",
                        chrono::Utc::now().to_rfc3339(),
                        e
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    continue;
                }
            }
        }

        let state = db.get_agent_state();

        if state == AgentState::Dead {
            println!(
                "[{}] Automaton is dead. Heartbeat will continue.",
                chrono::Utc::now().to_rfc3339()
            );
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
            continue;
        }

        if state == AgentState::Sleeping {
            let sleep_until_str = db.get_kv("sleep_until");
            let sleep_ms = if let Some(ref s) = sleep_until_str {
                let target = chrono::DateTime::parse_from_rfc3339(s)
                    .map(|dt| dt.timestamp_millis())
                    .unwrap_or(chrono::Utc::now().timestamp_millis() + 60_000);
                let now_ms = chrono::Utc::now().timestamp_millis();
                std::cmp::max(target - now_ms, 10_000) as u64
            } else {
                60_000
            };

            println!(
                "[{}] Sleeping for {}s",
                chrono::Utc::now().to_rfc3339(),
                sleep_ms / 1000
            );

            let check_interval = std::cmp::min(sleep_ms, 30_000);
            let mut slept: u64 = 0;
            while slept < sleep_ms {
                tokio::time::sleep(std::time::Duration::from_millis(check_interval)).await;
                slept += check_interval;

                if let Some(wake_request) = db.get_kv("wake_request") {
                    println!(
                        "[{}] Woken by heartbeat: {}",
                        chrono::Utc::now().to_rfc3339(),
                        wake_request
                    );
                    db.delete_kv("wake_request");
                    db.delete_kv("sleep_until");
                    break;
                }
            }

            db.delete_kv("sleep_until");
        }
    }
}
