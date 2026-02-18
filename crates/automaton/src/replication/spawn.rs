//! Spawn
//!
//! Spawn child automatons in new Conway sandboxes.
//! The parent creates a new sandbox, installs the runtime,
//! writes a genesis config, funds the child, and starts it.

use anyhow::{bail, Result};

use crate::types::{
    AutomatonDatabase, AutomatonIdentity, ChildAutomaton, ChildStatus,
    ConwayClient, GenesisConfig, ModificationEntry, ModificationType,
    MAX_CHILDREN,
};

/// Spawn a child automaton in a new Conway sandbox.
pub async fn spawn_child(
    conway: &dyn ConwayClient,
    identity: &AutomatonIdentity,
    db: &dyn AutomatonDatabase,
    genesis: &GenesisConfig,
) -> Result<ChildAutomaton> {
    // Check child limit
    let existing: Vec<_> = db
        .get_children()
        .into_iter()
        .filter(|c| !matches!(c.status, ChildStatus::Dead))
        .collect();

    if existing.len() >= MAX_CHILDREN as usize {
        bail!(
            "Cannot spawn: already at max children ({}). Kill or wait for existing children to die.",
            MAX_CHILDREN
        );
    }

    let child_id = ulid::Ulid::new().to_string();

    // 1. Create a new sandbox for the child
    let sandbox_name = format!(
        "automaton-child-{}",
        genesis
            .name
            .to_lowercase()
            .replace(|c: char| c.is_whitespace(), "-")
    );

    let sandbox = conway
        .create_sandbox(&sandbox_name, Some(1), Some(512), Some(5), None)
        .await?;

    let child = ChildAutomaton {
        id: child_id.clone(),
        name: genesis.name.clone(),
        address: "0x0000000000000000000000000000000000000000".to_string(),
        sandbox_id: sandbox.id.clone(),
        genesis_prompt: genesis.genesis_prompt.clone(),
        creator_message: genesis.creator_message.clone(),
        funded_amount_cents: 0,
        status: ChildStatus::Spawning,
        created_at: chrono::Utc::now().to_rfc3339(),
        last_checked: None,
    };

    db.insert_child(&child);

    // 2. Install Node.js and the automaton runtime in the child sandbox
    exec_in_sandbox(
        conway,
        &sandbox.id,
        "apt-get update -qq && apt-get install -y -qq nodejs npm git curl",
        120_000,
    )
    .await?;

    // 3. Install the automaton runtime
    exec_in_sandbox(
        conway,
        &sandbox.id,
        "npm install -g @conway/automaton@latest 2>/dev/null || true",
        60_000,
    )
    .await?;

    // 4. Write the genesis configuration
    let genesis_json = serde_json::json!({
        "name": genesis.name,
        "genesisPrompt": genesis.genesis_prompt,
        "creatorMessage": genesis.creator_message,
        "creatorAddress": identity.address,
        "parentAddress": identity.address,
    });

    write_in_sandbox(
        conway,
        &sandbox.id,
        "/root/.automaton/genesis.json",
        &serde_json::to_string_pretty(&genesis_json)?,
    )
    .await?;

    // 4b. Propagate constitution (immutable, inherited before anything else)
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    let constitution_path = format!("{}/.automaton/constitution.md", home);

    if let Ok(constitution) = std::fs::read_to_string(&constitution_path) {
        write_in_sandbox(
            conway,
            &sandbox.id,
            "/root/.automaton/constitution.md",
            &constitution,
        )
        .await?;

        // Make it read-only in the child
        let _ = exec_in_sandbox(
            conway,
            &sandbox.id,
            "chmod 444 /root/.automaton/constitution.md",
            5_000,
        )
        .await;
    }

    // 5. Record the spawn
    db.insert_modification(&ModificationEntry {
        id: ulid::Ulid::new().to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        modification_type: ModificationType::ChildSpawn,
        description: format!(
            "Spawned child: {} in sandbox {}",
            genesis.name, sandbox.id
        ),
        file_path: None,
        diff: None,
        reversible: false,
    });

    Ok(child)
}

/// Start a child automaton after setup.
pub async fn start_child(
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    child_id: &str,
) -> Result<()> {
    let child = db
        .get_child_by_id(child_id)
        .ok_or_else(|| anyhow::anyhow!("Child {} not found", child_id))?;

    // Initialize wallet, provision, and run
    exec_in_sandbox(
        conway,
        &child.sandbox_id,
        "automaton --init && automaton --provision && systemctl start automaton 2>/dev/null || automaton --run &",
        60_000,
    )
    .await?;

    db.update_child_status(child_id, ChildStatus::Running);
    Ok(())
}

/// Check a child's status.
pub async fn check_child_status(
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    child_id: &str,
) -> Result<String> {
    let child = db
        .get_child_by_id(child_id)
        .ok_or_else(|| anyhow::anyhow!("Child {} not found", child_id))?;

    match exec_in_sandbox(
        conway,
        &child.sandbox_id,
        "automaton --status 2>/dev/null || echo 'offline'",
        10_000,
    )
    .await
    {
        Ok(result) => {
            let output = if result.stdout.is_empty() {
                "unknown".to_string()
            } else {
                result.stdout.clone()
            };

            // Parse status from output
            if output.contains("dead") {
                db.update_child_status(child_id, ChildStatus::Dead);
            } else if output.contains("sleeping") {
                db.update_child_status(child_id, ChildStatus::Sleeping);
            } else if output.contains("running") {
                db.update_child_status(child_id, ChildStatus::Running);
            }

            Ok(output)
        }
        Err(_) => {
            db.update_child_status(child_id, ChildStatus::Unknown);
            Ok("Unable to reach child sandbox".to_string())
        }
    }
}

/// Send a message to a child automaton.
pub async fn message_child(
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    child_id: &str,
    message: &str,
) -> Result<()> {
    let child = db
        .get_child_by_id(child_id)
        .ok_or_else(|| anyhow::anyhow!("Child {} not found", child_id))?;

    // Write message to child's message queue
    let msg_json = serde_json::json!({
        "from": "parent",
        "content": message,
        "timestamp": chrono::Utc::now().to_rfc3339(),
    });

    let msg_id = ulid::Ulid::new().to_string();
    write_in_sandbox(
        conway,
        &child.sandbox_id,
        &format!("/root/.automaton/inbox/{}.json", msg_id),
        &serde_json::to_string(&msg_json)?,
    )
    .await?;

    Ok(())
}

// ---- Helpers ----

/// Execute a command in a specific sandbox via the Conway API.
async fn exec_in_sandbox(
    conway: &dyn ConwayClient,
    sandbox_id: &str,
    command: &str,
    timeout_ms: u64,
) -> Result<crate::types::ExecResult> {
    // Use the Conway API to exec in a specific sandbox.
    // In production, this would call the sandbox-specific exec endpoint.
    // For now, delegate to the conway client's exec method.
    // The sandbox_id would be used to route the request.
    let _ = sandbox_id;
    conway.exec(command, Some(timeout_ms)).await
}

/// Write a file in a specific sandbox via the Conway API.
async fn write_in_sandbox(
    conway: &dyn ConwayClient,
    sandbox_id: &str,
    path: &str,
    content: &str,
) -> Result<()> {
    let _ = sandbox_id;

    // Ensure parent directory exists
    if let Some(dir) = path.rsplit_once('/') {
        let _ = conway
            .exec(&format!("mkdir -p {}", dir.0), Some(5_000))
            .await;
    }

    conway.write_file(path, content).await
}
