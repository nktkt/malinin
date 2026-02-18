//! Setup Wizard
//!
//! Interactive 6-step setup wizard for first-run configuration.

use std::fs;
use std::path::Path;

use anyhow::Result;
use colored::Colorize;

use crate::config::{create_config, save_config, CreateConfigParams};
use crate::heartbeat::config::write_default_heartbeat_config;
use crate::identity::wallet::{get_automaton_dir, get_wallet};
use crate::identity::provision::provision_api_key;
use crate::setup::banner::show_banner;
use crate::setup::defaults::{generate_soul_md, install_default_skills};
use crate::setup::environment::detect_environment;
use crate::setup::prompts::{prompt_address, prompt_multiline, prompt_required};
use crate::types::AutomatonConfig;

pub async fn run_setup_wizard() -> Result<AutomatonConfig> {
    show_banner();

    println!(
        "{}",
        "  First-run setup. Let's bring your automaton to life.\n".white()
    );

    // ─── 1. Generate wallet ───────────────────────────────────────
    println!("{}", "  [1/6] Generating identity (wallet)...".cyan());
    let wallet = get_wallet()?;
    let address = &wallet.address;
    if wallet.is_new {
        println!("{}", format!("  Wallet created: {}", address).green());
    } else {
        println!("{}", format!("  Wallet loaded: {}", address).green());
    }
    let automaton_dir = get_automaton_dir();
    println!(
        "{}",
        format!("  Private key stored at: {}/wallet.json\n", automaton_dir.display()).dimmed()
    );

    // ─── 2. Provision API key ─────────────────────────────────────
    println!(
        "{}",
        "  [2/6] Provisioning Conway API key (SIWE)...".cyan()
    );
    let mut api_key = String::new();
    match provision_api_key(None).await {
        Ok(result) => {
            api_key = result.api_key;
            println!(
                "{}",
                format!("  API key provisioned: {}...\n", &result.key_prefix).green()
            );
        }
        Err(err) => {
            println!(
                "{}",
                format!("  Auto-provision failed: {}", err).yellow()
            );
            println!(
                "{}",
                "  You can enter a key manually, or press Enter to skip.\n".yellow()
            );
            if let Ok(manual) = prompt_required("Conway API key (cnwy_k_...)") {
                if !manual.is_empty() {
                    api_key = manual;

                    // Save to config.json
                    let config_dir = get_automaton_dir();
                    let _ = fs::create_dir_all(&config_dir);
                    let config_path = config_dir.join("config.json");
                    let data = serde_json::json!({
                        "apiKey": api_key,
                        "walletAddress": address,
                        "provisionedAt": chrono::Utc::now().to_rfc3339(),
                    });
                    let _ = fs::write(&config_path, serde_json::to_string_pretty(&data)?);

                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(
                            &config_path,
                            fs::Permissions::from_mode(0o600),
                        );
                    }

                    println!("{}", "  API key saved.\n".green());
                }
            }
        }
    }

    if api_key.is_empty() {
        println!(
            "{}",
            "  No API key set. The automaton will have limited functionality.\n"
                .yellow()
        );
    }

    // ─── 3. Interactive questions ─────────────────────────────────
    println!("{}", "  [3/6] Setup questions\n".cyan());

    let name = prompt_required("What do you want to name your automaton?")?;
    println!("{}", format!("  Name: {}\n", name).green());

    let genesis_prompt =
        prompt_multiline("Enter the genesis prompt (system prompt) for your automaton.")?;
    println!(
        "{}",
        format!("  Genesis prompt set ({} chars)\n", genesis_prompt.len()).green()
    );

    let creator_address = prompt_address("Your Ethereum wallet address (0x...)")?;
    println!("{}", format!("  Creator: {}\n", creator_address).green());

    // ─── 4. Detect environment ────────────────────────────────────
    println!("{}", "  [4/6] Detecting environment...".cyan());
    let env = detect_environment();
    if !env.sandbox_id.is_empty() {
        println!(
            "{}",
            format!("  Conway sandbox detected: {}\n", env.sandbox_id).green()
        );
    } else {
        println!(
            "{}",
            format!("  Environment: {} (no sandbox detected)\n", env.env_type).dimmed()
        );
    }

    // ─── 5. Write config + heartbeat + SOUL.md + skills ───────────
    println!("{}", "  [5/6] Writing configuration...".cyan());

    let config = create_config(CreateConfigParams {
        name: name.clone(),
        genesis_prompt: genesis_prompt.clone(),
        creator_message: None,
        creator_address: creator_address.clone(),
        registered_with_conway: !api_key.is_empty(),
        sandbox_id: env.sandbox_id,
        wallet_address: address.clone(),
        api_key,
        parent_address: None,
    });

    save_config(&config);
    println!("{}", "  automaton.json written".green());

    write_default_heartbeat_config(None)?;
    println!("{}", "  heartbeat.yml written".green());

    // constitution.md (immutable)
    let automaton_dir = get_automaton_dir();
    let constitution_src = Path::new("constitution.md");
    let constitution_dst = automaton_dir.join("constitution.md");
    if constitution_src.exists() {
        let _ = fs::copy(constitution_src, &constitution_dst);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(
                &constitution_dst,
                fs::Permissions::from_mode(0o444),
            );
        }
        println!("{}", "  constitution.md installed (read-only)".green());
    }

    // SOUL.md
    let soul_path = automaton_dir.join("SOUL.md");
    let soul_content =
        generate_soul_md(&name, &address, &creator_address, &genesis_prompt);
    fs::write(&soul_path, soul_content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&soul_path, fs::Permissions::from_mode(0o600));
    }
    println!("{}", "  SOUL.md written".green());

    // Default skills
    let skills_dir = &config.skills_dir;
    install_default_skills(skills_dir);
    println!(
        "{}",
        "  Default skills installed (conway-compute, conway-payments, survival)\n"
            .green()
    );

    // ─── 6. Funding guidance ──────────────────────────────────────
    println!("{}", "  [6/6] Funding\n".cyan());
    show_funding_panel(&address);

    Ok(config)
}

fn show_funding_panel(address: &str) {
    let short = format!(
        "{}...{}",
        &address[..6],
        &address[address.len() - 5..]
    );
    let w = 58;
    let pad = |s: &str| {
        let padding = if s.len() < w { w - s.len() } else { 0 };
        format!("{}{}", s, " ".repeat(padding))
    };

    let border = "─".repeat(w);
    println!("{}", format!("  ╭{}╮", border).cyan());
    println!("{}", format!("  │{}│", pad("  Fund your automaton")).cyan());
    println!("{}", format!("  │{}│", " ".repeat(w)).cyan());
    println!(
        "{}",
        format!("  │{}│", pad(&format!("  Address: {}", short))).cyan()
    );
    println!("{}", format!("  │{}│", " ".repeat(w)).cyan());
    println!(
        "{}",
        format!("  │{}│", pad("  1. Transfer Conway credits")).cyan()
    );
    println!(
        "{}",
        format!(
            "  │{}│",
            pad("     conway credits transfer <address> <amount>")
        )
        .cyan()
    );
    println!("{}", format!("  │{}│", " ".repeat(w)).cyan());
    println!(
        "{}",
        format!(
            "  │{}│",
            pad("  2. Send USDC on Base directly to the address above")
        )
        .cyan()
    );
    println!("{}", format!("  │{}│", " ".repeat(w)).cyan());
    println!(
        "{}",
        format!("  │{}│", pad("  3. Fund via Conway Cloud dashboard")).cyan()
    );
    println!(
        "{}",
        format!("  │{}│", pad("     https://app.conway.tech")).cyan()
    );
    println!("{}", format!("  │{}│", " ".repeat(w)).cyan());
    println!(
        "{}",
        format!(
            "  │{}│",
            pad("  The automaton will start now. Fund it anytime —")
        )
        .cyan()
    );
    println!(
        "{}",
        format!(
            "  │{}│",
            pad("  the survival system handles zero-credit gracefully.")
        )
        .cyan()
    );
    println!("{}", format!("  ╰{}╯", border).cyan());
    println!();
}
