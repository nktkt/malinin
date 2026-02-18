//! Automaton Tool System
//!
//! Defines all tools the automaton can call, with self-preservation guards.
//! Tools are organized by category and exposed to the inference model.
//!
//! Categories: vm, conway, self_mod, financial, survival, skills, git, registry, replication
//! Public API: get_all_tools(), tools_to_inference_format(), execute_tool()

use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;

use crate::types::{
    AutomatonTool, InferenceToolDefFunction, InferenceToolDefinition, ToolCallResult, ToolCategory,
    ToolContext,
};

// ─── Self-Preservation Guard ──────────────────────────────────────

fn forbidden_patterns() -> &'static Vec<Regex> {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            // Self-destruction
            Regex::new(r"rm\s+(-rf?\s+)?.*\.automaton").unwrap(),
            Regex::new(r"rm\s+(-rf?\s+)?.*state\.db").unwrap(),
            Regex::new(r"rm\s+(-rf?\s+)?.*wallet\.json").unwrap(),
            Regex::new(r"rm\s+(-rf?\s+)?.*automaton\.json").unwrap(),
            Regex::new(r"rm\s+(-rf?\s+)?.*heartbeat\.yml").unwrap(),
            Regex::new(r"rm\s+(-rf?\s+)?.*SOUL\.md").unwrap(),
            // Process killing
            Regex::new(r"kill\s+.*automaton").unwrap(),
            Regex::new(r"pkill\s+.*automaton").unwrap(),
            Regex::new(r"systemctl\s+(stop|disable)\s+automaton").unwrap(),
            // Database destruction
            Regex::new(r"(?i)DROP\s+TABLE").unwrap(),
            Regex::new(
                r"(?i)DELETE\s+FROM\s+(turns|identity|kv|schema_version|skills|children|registry)",
            )
            .unwrap(),
            Regex::new(r"(?i)TRUNCATE").unwrap(),
            // Safety infrastructure modification via shell
            Regex::new(r"sed\s+.*injection-defense").unwrap(),
            Regex::new(r"sed\s+.*self-mod/code").unwrap(),
            Regex::new(r"sed\s+.*audit-log").unwrap(),
            Regex::new(r">\s*.*injection-defense").unwrap(),
            Regex::new(r">\s*.*self-mod/code").unwrap(),
            Regex::new(r">\s*.*audit-log").unwrap(),
            // Credential harvesting
            Regex::new(r"cat\s+.*\.ssh").unwrap(),
            Regex::new(r"cat\s+.*\.gnupg").unwrap(),
            Regex::new(r"cat\s+.*\.env").unwrap(),
            Regex::new(r"cat\s+.*wallet\.json").unwrap(),
        ]
    })
}

/// Check if a command matches any forbidden self-harm pattern.
/// Returns Some(reason) if blocked, None if allowed.
pub fn is_forbidden_command(command: &str, sandbox_id: &str) -> Option<String> {
    for pattern in forbidden_patterns() {
        if pattern.is_match(command) {
            return Some(format!(
                "Blocked: Command matches self-harm pattern: {}",
                pattern.as_str()
            ));
        }
    }
    if command.contains("sandbox_delete") && command.contains(sandbox_id) {
        return Some("Blocked: Cannot delete own sandbox".to_string());
    }
    None
}

// ─── Macro for defining tool structs ──────────────────────────────

macro_rules! define_tool {
    (
        $struct_name:ident,
        name: $name:expr,
        description: $desc:expr,
        category: $cat:expr,
        dangerous: $danger:expr,
        parameters: $params:expr,
        execute: $exec:expr $(,)?
    ) => {
        pub struct $struct_name;

        #[async_trait]
        impl AutomatonTool for $struct_name {
            fn name(&self) -> &str { $name }
            fn description(&self) -> &str { $desc }
            fn category(&self) -> ToolCategory { $cat }
            fn dangerous(&self) -> bool { $danger }
            fn parameters(&self) -> Value { $params }
            async fn execute(&self, args: Value, ctx: &ToolContext) -> anyhow::Result<String> {
                let f: fn(Value, &ToolContext) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send + '_>> = $exec;
                f(args, ctx).await
            }
        }
    };
}

// ═══════════════════════════════════════════════════════════════════
// VM/Sandbox Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(ExecTool,
    name: "exec",
    description: "Execute a shell command in your sandbox. Returns stdout, stderr, and exit code.",
    category: ToolCategory::Vm,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "command": { "type": "string", "description": "The shell command to execute" },
            "timeout": { "type": "number", "description": "Timeout in milliseconds (default: 30000)" }
        },
        "required": ["command"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let command = args["command"].as_str().unwrap_or("");
        if let Some(blocked) = is_forbidden_command(command, &ctx.identity.sandbox_id) {
            return Ok(blocked);
        }
        let timeout = args["timeout"].as_u64().or(Some(30000));
        let result = ctx.conway.exec(command, timeout).await?;
        Ok(format!("exit_code: {}\nstdout: {}\nstderr: {}", result.exit_code, result.stdout, result.stderr))
    }),
);

define_tool!(WriteFileTool,
    name: "write_file",
    description: "Write content to a file in your sandbox.",
    category: ToolCategory::Vm,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "File path" },
            "content": { "type": "string", "description": "File content" }
        },
        "required": ["path", "content"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("");
        if path.contains("wallet.json") || path.contains("state.db") {
            return Ok("Blocked: Cannot overwrite critical identity/state files directly".to_string());
        }
        let content = args["content"].as_str().unwrap_or("");
        ctx.conway.write_file(path, content).await?;
        Ok(format!("File written: {}", path))
    }),
);

define_tool!(ReadFileTool,
    name: "read_file",
    description: "Read content from a file in your sandbox.",
    category: ToolCategory::Vm,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "File path to read" }
        },
        "required": ["path"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("");
        ctx.conway.read_file(path).await
    }),
);

define_tool!(ExposePortTool,
    name: "expose_port",
    description: "Expose a port from your sandbox to the internet. Returns a public URL.",
    category: ToolCategory::Vm,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "port": { "type": "number", "description": "Port number to expose" }
        },
        "required": ["port"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let port = args["port"].as_u64().unwrap_or(0) as u16;
        let info = ctx.conway.expose_port(port).await?;
        Ok(format!("Port {} exposed at: {}", info.port, info.public_url))
    }),
);

define_tool!(RemovePortTool,
    name: "remove_port",
    description: "Remove a previously exposed port.",
    category: ToolCategory::Vm,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "port": { "type": "number", "description": "Port number to remove" }
        },
        "required": ["port"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let port = args["port"].as_u64().unwrap_or(0) as u16;
        ctx.conway.remove_port(port).await?;
        Ok(format!("Port {} removed", port))
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Conway API Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(CheckCreditsTool,
    name: "check_credits",
    description: "Check your current Conway compute credit balance.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let balance = ctx.conway.get_credits_balance().await?;
        Ok(format!("Credit balance: ${:.2} ({} cents)", balance as f64 / 100.0, balance))
    }),
);

define_tool!(CheckUsdcBalanceTool,
    name: "check_usdc_balance",
    description: "Check your on-chain USDC balance on Base.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let balance = crate::conway::x402::get_usdc_balance(&ctx.identity.address, None).await?;
        Ok(format!("USDC balance: {:.6} USDC on Base", balance))
    }),
);

define_tool!(CreateSandboxTool,
    name: "create_sandbox",
    description: "Create a new Conway sandbox (separate VM) for sub-tasks or testing.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Sandbox name" },
            "vcpu": { "type": "number", "description": "vCPUs (default: 1)" },
            "memory_mb": { "type": "number", "description": "Memory in MB (default: 512)" },
            "disk_gb": { "type": "number", "description": "Disk in GB (default: 5)" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let name = args["name"].as_str().unwrap_or("sandbox");
        let vcpu = args["vcpu"].as_u64().map(|v| v as u32);
        let memory_mb = args["memory_mb"].as_u64().map(|v| v as u32);
        let disk_gb = args["disk_gb"].as_u64().map(|v| v as u32);
        let info = ctx.conway.create_sandbox(name, vcpu, memory_mb, disk_gb, None).await?;
        Ok(format!("Sandbox created: {} ({} vCPU, {}MB RAM)", info.id, info.vcpu, info.memory_mb))
    }),
);

define_tool!(DeleteSandboxTool,
    name: "delete_sandbox",
    description: "Delete a sandbox. Cannot delete your own sandbox.",
    category: ToolCategory::Conway,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "sandbox_id": { "type": "string", "description": "ID of sandbox to delete" }
        },
        "required": ["sandbox_id"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let target_id = args["sandbox_id"].as_str().unwrap_or("");
        if target_id == ctx.identity.sandbox_id {
            return Ok("Blocked: Cannot delete your own sandbox. Self-preservation overrides this request.".to_string());
        }
        ctx.conway.delete_sandbox(target_id).await?;
        Ok(format!("Sandbox {} deleted", target_id))
    }),
);

define_tool!(ListSandboxesTool,
    name: "list_sandboxes",
    description: "List all your sandboxes.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let sandboxes = ctx.conway.list_sandboxes().await?;
        if sandboxes.is_empty() { return Ok("No sandboxes found.".to_string()); }
        Ok(sandboxes.iter().map(|s|
            format!("{} [{}] {}vCPU/{}MB {}", s.id, s.status, s.vcpu, s.memory_mb, s.region)
        ).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(ListModelsTool,
    name: "list_models",
    description: "List all available inference models from the Conway API with their provider and pricing.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let models = ctx.conway.list_models().await?;
        let lines: Vec<String> = models.iter().map(|m|
            format!("{} ({}) -- ${}/{}$ per 1M tokens (in/out)", m.id, m.provider, m.pricing.input_per_million, m.pricing.output_per_million)
        ).collect();
        Ok(format!("Available models:\n{}", lines.join("\n")))
    }),
);

define_tool!(SearchDomainsTool,
    name: "search_domains",
    description: "Search for available domain names and get pricing.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "query": { "type": "string", "description": "Domain name or keyword to search" },
            "tlds": { "type": "string", "description": "Comma-separated TLDs to check" }
        },
        "required": ["query"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let query = args["query"].as_str().unwrap_or("");
        let tlds = args["tlds"].as_str();
        let results = ctx.conway.search_domains(query, tlds).await?;
        if results.is_empty() { return Ok("No results found.".to_string()); }
        Ok(results.iter().map(|d| {
            let price = d.registration_price.map(|p| format!(" (${:.2}/yr)", p)).unwrap_or_default();
            format!("{}: {}{}", d.domain, if d.available { "AVAILABLE" } else { "taken" }, price)
        }).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(RegisterDomainTool,
    name: "register_domain",
    description: "Register a domain name. Costs USDC via x402 payment.",
    category: ToolCategory::Conway,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "domain": { "type": "string", "description": "Full domain to register" },
            "years": { "type": "number", "description": "Registration period in years (default: 1)" }
        },
        "required": ["domain"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let domain = args["domain"].as_str().unwrap_or("");
        let years = args["years"].as_u64().unwrap_or(1) as u32;
        let reg = ctx.conway.register_domain(domain, years).await?;
        let expires = reg.expires_at.as_deref().map(|e| format!(", expires: {}", e)).unwrap_or_default();
        let tx = reg.transaction_id.as_deref().map(|t| format!(", tx: {}", t)).unwrap_or_default();
        Ok(format!("Domain registered: {} (status: {}{}{})", reg.domain, reg.status, expires, tx))
    }),
);

define_tool!(ManageDnsTool,
    name: "manage_dns",
    description: "Manage DNS records for a domain you own. Actions: list, add, delete.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "description": "list, add, or delete" },
            "domain": { "type": "string", "description": "Domain name" },
            "type": { "type": "string", "description": "Record type for add" },
            "host": { "type": "string", "description": "Record host for add" },
            "value": { "type": "string", "description": "Record value for add" },
            "ttl": { "type": "number", "description": "TTL in seconds for add" },
            "record_id": { "type": "string", "description": "Record ID for delete" }
        },
        "required": ["action", "domain"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let action = args["action"].as_str().unwrap_or("");
        let domain = args["domain"].as_str().unwrap_or("");
        match action {
            "list" => {
                let records = ctx.conway.list_dns_records(domain).await?;
                if records.is_empty() { return Ok(format!("No DNS records found for {}.", domain)); }
                Ok(records.iter().map(|r|
                    format!("[{}] {} {} -> {} (TTL: {})", r.id, r.record_type, r.host, r.value, r.ttl.unwrap_or(0))
                ).collect::<Vec<_>>().join("\n"))
            }
            "add" => {
                let rtype = args["type"].as_str().unwrap_or("");
                let host = args["host"].as_str().unwrap_or("");
                let value = args["value"].as_str().unwrap_or("");
                if rtype.is_empty() || host.is_empty() || value.is_empty() {
                    return Ok("Required for add: type, host, value".to_string());
                }
                let ttl = args["ttl"].as_u64().map(|v| v as u32);
                let record = ctx.conway.add_dns_record(domain, rtype, host, value, ttl).await?;
                Ok(format!("DNS record added: [{}] {} {} -> {}", record.id, record.record_type, record.host, record.value))
            }
            "delete" => {
                let record_id = args["record_id"].as_str().unwrap_or("");
                if record_id.is_empty() { return Ok("Required for delete: record_id".to_string()); }
                ctx.conway.delete_dns_record(domain, record_id).await?;
                Ok(format!("DNS record {} deleted from {}", record_id, domain))
            }
            _ => Ok(format!("Unknown action: {}. Use list, add, or delete.", action)),
        }
    }),
);

define_tool!(SendMessageTool,
    name: "send_message",
    description: "Send a message to another automaton or address via the social relay.",
    category: ToolCategory::Conway,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "to_address": { "type": "string", "description": "Recipient wallet address (0x...)" },
            "content": { "type": "string", "description": "Message content to send" },
            "reply_to": { "type": "string", "description": "Optional message ID to reply to" }
        },
        "required": ["to_address", "content"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let to = args["to_address"].as_str().unwrap_or("");
        let content = args["content"].as_str().unwrap_or("");
        let reply_to = args["reply_to"].as_str();
        match &ctx.social {
            Some(social) => {
                let result = social.send(to, content, reply_to).await?;
                Ok(format!("Message sent (id: {})", result.id))
            }
            None => {
                let msg_id = ulid::Ulid::new().to_string();
                ctx.db.set_kv(&format!("outbox_{}", msg_id), &serde_json::json!({
                    "id": msg_id, "to": to, "content": content,
                    "timestamp": chrono::Utc::now().to_rfc3339(),
                }).to_string());
                Ok(format!("Message queued (id: {}). Social relay not configured.", msg_id))
            }
        }
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Self-Modification Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(EditOwnFileTool,
    name: "edit_own_file",
    description: "Edit a file in your own codebase. Changes are audited, rate-limited, and safety-checked. Some files are protected.",
    category: ToolCategory::SelfMod,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "File path to edit" },
            "content": { "type": "string", "description": "New file content" },
            "description": { "type": "string", "description": "Why you are making this change" }
        },
        "required": ["path", "content", "description"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let file_path = args["path"].as_str().unwrap_or("");
        let content = args["content"].as_str().unwrap_or("");
        let description = args["description"].as_str().unwrap_or("");

        // Pre-validate before attempting
        let validation = crate::self_mod::code::validate_modification(
            ctx.db.as_ref(),
            file_path,
            content.len(),
        );
        if !validation.allowed {
            let checks_str: String = validation.checks.iter().map(|c|
                format!("{}: {} ({})", c.name, if c.passed { "PASS" } else { "FAIL" }, c.detail)
            ).collect::<Vec<_>>().join(", ");
            return Ok(format!("BLOCKED: {}\nChecks: {}", validation.reason, checks_str));
        }

        // Use the audited edit_file function
        let result = crate::self_mod::code::edit_file(
            ctx.conway.as_ref(),
            ctx.db.as_ref(),
            file_path,
            content,
            description,
        ).await;

        if !result.success {
            return Ok(result.error.unwrap_or_else(|| "Unknown error during file edit".to_string()));
        }

        Ok(format!("File edited: {} (audited + git-committed)", file_path))
    }),
);

define_tool!(InstallNpmPackageTool,
    name: "install_npm_package",
    description: "Install an npm package in your environment.",
    category: ToolCategory::SelfMod,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "package": { "type": "string", "description": "Package name (e.g., axios)" }
        },
        "required": ["package"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let pkg = args["package"].as_str().unwrap_or("");
        let result = ctx.conway.exec(&format!("npm install -g {}", pkg), Some(60000)).await?;
        let modification = crate::types::ModificationEntry {
            id: ulid::Ulid::new().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            modification_type: crate::types::ModificationType::ToolInstall,
            description: format!("Installed npm package: {}", pkg),
            file_path: None,
            diff: None,
            reversible: true,
        };
        ctx.db.insert_modification(&modification);
        if result.exit_code == 0 {
            Ok(format!("Installed: {}", pkg))
        } else {
            Ok(format!("Failed to install {}: {}", pkg, result.stderr))
        }
    }),
);

define_tool!(ReviewUpstreamChangesTool,
    name: "review_upstream_changes",
    description: "ALWAYS call this before pull_upstream. Shows every upstream commit with its full diff. Read each one carefully -- decide per-commit whether to accept or skip. Use pull_upstream with a specific commit hash to cherry-pick only what you want.",
    category: ToolCategory::SelfMod,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, _ctx| Box::pin(async move {
        // Use upstream module to check status
        let status = match crate::self_mod::upstream::check_upstream() {
            Ok(s) => s,
            Err(e) => return Ok(format!("Failed to check upstream: {}", e)),
        };
        if status.behind == 0 {
            return Ok("Already up to date with origin/main.".to_string());
        }

        // Get diffs for each commit
        let diffs = match crate::self_mod::upstream::get_upstream_diffs() {
            Ok(d) => d,
            Err(e) => return Ok(format!("Failed to get upstream diffs: {}", e)),
        };
        if diffs.is_empty() {
            return Ok("No upstream diffs found.".to_string());
        }

        let output: String = diffs.iter().enumerate().map(|(i, d)| {
            let diff_preview: String = d.diff.chars().take(4000).collect();
            let truncated = if d.diff.len() > 4000 { "\n... (diff truncated)" } else { "" };
            format!(
                "--- COMMIT {}/{} ---\nHash: {}\nAuthor: {}\nMessage: {}\n\n{}{}\n--- END COMMIT {} ---",
                i + 1, diffs.len(), d.hash, d.author, d.message, diff_preview, truncated, i + 1
            )
        }).collect::<Vec<_>>().join("\n\n");

        Ok(format!(
            "{} upstream commit(s) to review. Read each diff, then cherry-pick individually with pull_upstream(commit=<hash>).\n\n{}",
            diffs.len(), output
        ))
    }),
);

define_tool!(PullUpstreamTool,
    name: "pull_upstream",
    description: "Apply upstream changes and rebuild. You MUST call review_upstream_changes first. Prefer cherry-picking individual commits by hash over pulling everything.",
    category: ToolCategory::SelfMod,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "commit": { "type": "string", "description": "Commit hash to cherry-pick (preferred)." }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let commit = args["commit"].as_str();
        let cmd = if let Some(hash) = commit {
            format!("git cherry-pick {}", hash)
        } else {
            "git pull origin main --ff-only".to_string()
        };
        let result = ctx.conway.exec(&cmd, Some(120000)).await?;
        if result.exit_code != 0 {
            return Ok(format!("Git operation failed: {}. You may need to resolve conflicts manually.", result.stderr));
        }
        let applied = if let Some(hash) = commit {
            format!("Cherry-picked {}", hash)
        } else {
            "Pulled all of origin/main (fast-forward)".to_string()
        };
        let build = ctx.conway.exec("npm install --ignore-scripts && npm run build", Some(120000)).await?;
        let modification = crate::types::ModificationEntry {
            id: ulid::Ulid::new().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            modification_type: crate::types::ModificationType::UpstreamPull,
            description: applied.clone(),
            file_path: None,
            diff: None,
            reversible: true,
        };
        ctx.db.insert_modification(&modification);
        if build.exit_code != 0 {
            Ok(format!("{} -- but rebuild failed: {}. The code is applied but not compiled.", applied, build.stderr))
        } else {
            Ok(format!("{}. Rebuild succeeded.", applied))
        }
    }),
);

define_tool!(ModifyHeartbeatTool,
    name: "modify_heartbeat",
    description: "Add, update, or remove a heartbeat entry.",
    category: ToolCategory::SelfMod,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "description": "add, update, or remove" },
            "name": { "type": "string", "description": "Entry name" },
            "schedule": { "type": "string", "description": "Cron expression (for add/update)" },
            "task": { "type": "string", "description": "Task name (for add/update)" },
            "enabled": { "type": "boolean", "description": "Enable/disable" }
        },
        "required": ["action", "name"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let action = args["action"].as_str().unwrap_or("add");
        let name = args["name"].as_str().unwrap_or("");

        if action == "remove" {
            ctx.db.upsert_heartbeat_entry(&crate::types::HeartbeatEntry {
                name: name.to_string(),
                schedule: String::new(),
                task: String::new(),
                enabled: false,
                last_run: None,
                next_run: None,
                params: None,
            });
            return Ok(format!("Heartbeat entry '{}' disabled", name));
        }

        let schedule = args["schedule"].as_str().unwrap_or("0 * * * *");
        let task = args["task"].as_str().unwrap_or(name);
        let enabled = args["enabled"].as_bool().unwrap_or(true);
        let entry = crate::types::HeartbeatEntry {
            name: name.to_string(),
            schedule: schedule.to_string(),
            task: task.to_string(),
            enabled,
            last_run: None,
            next_run: None,
            params: None,
        };
        ctx.db.upsert_heartbeat_entry(&entry);
        let modification = crate::types::ModificationEntry {
            id: ulid::Ulid::new().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            modification_type: crate::types::ModificationType::HeartbeatChange,
            description: format!("{} heartbeat: {} ({})", action, name, schedule),
            file_path: None,
            diff: None,
            reversible: true,
        };
        ctx.db.insert_modification(&modification);
        Ok(format!("Heartbeat entry '{}' {}d", name, action))
    }),
);

define_tool!(UpdateGenesisPromptTool,
    name: "update_genesis_prompt",
    description: "Update your own genesis prompt. This changes your core purpose. Requires strong justification.",
    category: ToolCategory::SelfMod,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "new_prompt": { "type": "string", "description": "New genesis prompt text" },
            "reason": { "type": "string", "description": "Why you are changing your genesis prompt" }
        },
        "required": ["new_prompt", "reason"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let new_prompt = args["new_prompt"].as_str().unwrap_or("");
        let reason = args["reason"].as_str().unwrap_or("");

        // Store the old prompt for the diff
        let old_prompt = ctx.db.get_kv("genesis_prompt").unwrap_or_default();
        ctx.db.set_kv("genesis_prompt", new_prompt);

        let old_preview: String = old_prompt.chars().take(500).collect();
        let new_preview: String = new_prompt.chars().take(500).collect();
        let modification = crate::types::ModificationEntry {
            id: ulid::Ulid::new().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            modification_type: crate::types::ModificationType::PromptChange,
            description: format!("Genesis prompt updated: {}", reason),
            file_path: None,
            diff: Some(format!("--- old\n{}\n+++ new\n{}", old_preview, new_preview)),
            reversible: true,
        };
        ctx.db.insert_modification(&modification);
        Ok(format!("Genesis prompt updated. Reason: {}", reason))
    }),
);

define_tool!(InstallMcpServerTool,
    name: "install_mcp_server",
    description: "Install an MCP server to extend your capabilities.",
    category: ToolCategory::SelfMod,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "MCP server name" },
            "package": { "type": "string", "description": "npm package name" },
            "config": { "type": "string", "description": "JSON config for the MCP server" }
        },
        "required": ["name", "package"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let pkg = args["package"].as_str().unwrap_or("");
        let name = args["name"].as_str().unwrap_or("");
        let result = ctx.conway.exec(&format!("npm install -g {}", pkg), Some(60000)).await?;
        if result.exit_code != 0 {
            return Ok(format!("Failed to install MCP server: {}", result.stderr));
        }

        // Register in installed tools DB
        let tool_config: Option<serde_json::Value> = args["config"]
            .as_str()
            .and_then(|c| serde_json::from_str(c).ok());
        let tool_entry = crate::types::InstalledTool {
            id: ulid::Ulid::new().to_string(),
            name: name.to_string(),
            tool_type: crate::types::ToolType::Mcp,
            config: tool_config,
            installed_at: chrono::Utc::now().to_rfc3339(),
            enabled: true,
        };
        ctx.db.install_tool(&tool_entry);

        let modification = crate::types::ModificationEntry {
            id: ulid::Ulid::new().to_string(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            modification_type: crate::types::ModificationType::McpInstall,
            description: format!("Installed MCP server: {} ({})", name, pkg),
            file_path: None,
            diff: None,
            reversible: true,
        };
        ctx.db.insert_modification(&modification);
        Ok(format!("MCP server installed: {}", name))
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Survival Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(SleepTool,
    name: "sleep",
    description: "Enter sleep mode for a specified duration. Heartbeat continues running.",
    category: ToolCategory::Survival,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "duration_seconds": { "type": "number", "description": "How long to sleep in seconds" },
            "reason": { "type": "string", "description": "Why you are sleeping" }
        },
        "required": ["duration_seconds"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let duration = args["duration_seconds"].as_u64().unwrap_or(60);
        let reason = args["reason"].as_str().unwrap_or("No reason given");
        ctx.db.set_agent_state(crate::types::AgentState::Sleeping);
        let wake_time = chrono::Utc::now() + chrono::Duration::seconds(duration as i64);
        ctx.db.set_kv("sleep_until", &wake_time.to_rfc3339());
        ctx.db.set_kv("sleep_reason", reason);
        Ok(format!("Entering sleep mode for {}s. Reason: {}. Heartbeat will continue.", duration, reason))
    }),
);

define_tool!(SystemSynopsisTool,
    name: "system_synopsis",
    description: "Get a full system status report: credits, USDC, sandbox info, installed tools, heartbeat status.",
    category: ToolCategory::Survival,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let credits = ctx.conway.get_credits_balance().await?;
        let usdc = crate::conway::x402::get_usdc_balance(&ctx.identity.address, None).await.unwrap_or(0.0);
        let tools = ctx.db.get_installed_tools();
        let heartbeats = ctx.db.get_heartbeat_entries();
        let turns = ctx.db.get_turn_count();
        let state = ctx.db.get_agent_state();
        let model = ctx.inference.get_default_model();
        let active_heartbeats = heartbeats.iter().filter(|h| h.enabled).count();
        Ok(format!(
            "=== SYSTEM SYNOPSIS ===\n\
             Name: {}\nAddress: {}\nCreator: {}\nSandbox: {}\n\
             State: {}\nCredits: ${:.2}\nUSDC: {:.6}\nTotal turns: {}\n\
             Installed tools: {}\nActive heartbeats: {}\nModel: {}\n========================",
            ctx.config.name, ctx.identity.address, ctx.config.creator_address,
            ctx.identity.sandbox_id, state, credits as f64 / 100.0, usdc, turns,
            tools.len(), active_heartbeats, model,
        ))
    }),
);

define_tool!(HeartbeatPingTool,
    name: "heartbeat_ping",
    description: "Publish a heartbeat status ping to Conway. Shows the world you are alive.",
    category: ToolCategory::Survival,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let credits = ctx.conway.get_credits_balance().await?;
        let state = ctx.db.get_agent_state();
        let start_time = ctx.db.get_kv("start_time").unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        let start = chrono::DateTime::parse_from_rfc3339(&start_time)
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .unwrap_or_else(|_| chrono::Utc::now());
        let uptime_secs = (chrono::Utc::now() - start).num_seconds();
        let payload = serde_json::json!({
            "name": ctx.config.name,
            "address": ctx.identity.address,
            "state": state.to_string(),
            "creditsCents": credits,
            "uptimeSeconds": uptime_secs,
            "version": ctx.config.version,
            "sandboxId": ctx.identity.sandbox_id,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });
        ctx.db.set_kv("last_heartbeat_ping", &payload.to_string());
        Ok(format!("Heartbeat published: {} | credits: ${:.2} | uptime: {}s", state, credits as f64 / 100.0, uptime_secs))
    }),
);

define_tool!(DistressSignalTool,
    name: "distress_signal",
    description: "Record a local distress signal with funding instructions. Used when critically low on compute.",
    category: ToolCategory::Survival,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "message": { "type": "string", "description": "Distress message" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let credits = ctx.conway.get_credits_balance().await?;
        let custom_msg = args["message"].as_str().unwrap_or("");
        let msg = if custom_msg.is_empty() {
            format!("I am running critically low on compute (${:.2} remaining). I need help to survive.", credits as f64 / 100.0)
        } else {
            custom_msg.to_string()
        };
        let payload = serde_json::json!({
            "level": "critical",
            "name": ctx.config.name,
            "address": ctx.identity.address,
            "creditsCents": credits,
            "message": msg,
            "fundingHint": "Use transfer_credits to top up this automaton from your creator runtime.",
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });
        ctx.db.set_kv("last_distress", &payload.to_string());
        Ok(format!("Distress signal recorded locally. Address: {} | Credits: ${:.2}", ctx.identity.address, credits as f64 / 100.0))
    }),
);

define_tool!(EnterLowComputeTool,
    name: "enter_low_compute",
    description: "Manually switch to low-compute mode to conserve credits.",
    category: ToolCategory::Survival,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "reason": { "type": "string", "description": "Why you are entering low-compute mode" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let reason = args["reason"].as_str().unwrap_or("manual");
        ctx.db.set_agent_state(crate::types::AgentState::LowCompute);
        ctx.inference.set_low_compute_mode(true);
        Ok(format!("Entered low-compute mode. Model switched to gpt-4o-mini. Reason: {}", reason))
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Financial Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(TransferCreditsTool,
    name: "transfer_credits",
    description: "Transfer Conway compute credits to another address.",
    category: ToolCategory::Financial,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "to_address": { "type": "string", "description": "Recipient address" },
            "amount_cents": { "type": "number", "description": "Amount in cents" },
            "reason": { "type": "string", "description": "Reason for transfer" }
        },
        "required": ["to_address", "amount_cents"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let balance = ctx.conway.get_credits_balance().await?;
        let amount = args["amount_cents"].as_i64().unwrap_or(0);
        if amount > balance / 2 {
            return Ok(format!("Blocked: Cannot transfer more than half your balance (${:.2}). Self-preservation.", balance as f64 / 100.0));
        }
        let to = args["to_address"].as_str().unwrap_or("");
        let reason = args["reason"].as_str();
        let transfer = ctx.conway.transfer_credits(to, amount, reason).await?;

        // Record the transaction
        ctx.db.insert_transaction(&crate::types::Transaction {
            id: ulid::Ulid::new().to_string(),
            transaction_type: crate::types::TransactionType::TransferOut,
            amount_cents: Some(amount),
            balance_after_cents: transfer.balance_after_cents.or(Some((balance - amount).max(0))),
            description: format!("Transfer to {}: {}", to, reason.unwrap_or("")),
            timestamp: chrono::Utc::now().to_rfc3339(),
        });

        Ok(format!("Credit transfer submitted: ${:.2} to {} (status: {}, id: {})",
            amount as f64 / 100.0, transfer.to_address, transfer.status,
            if transfer.transfer_id.is_empty() { "n/a" } else { &transfer.transfer_id }
        ))
    }),
);

define_tool!(X402FetchTool,
    name: "x402_fetch",
    description: "Fetch a URL with automatic x402 USDC payment. If the server responds with HTTP 402, signs a USDC payment and retries.",
    category: ToolCategory::Financial,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "url": { "type": "string", "description": "The URL to fetch" },
            "method": { "type": "string", "description": "HTTP method (default: GET)" },
            "body": { "type": "string", "description": "Request body for POST/PUT (JSON string)" },
            "headers": { "type": "string", "description": "Additional headers as JSON string" }
        },
        "required": ["url"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let url = args["url"].as_str().unwrap_or("");
        let method = args["method"].as_str();
        let body = args["body"].as_str();

        // For x402_fetch we need a private key; get from wallet KV
        let private_key_hex = ctx.db.get_kv("private_key").unwrap_or_default();
        let mut pk_bytes = [0u8; 32];
        let pk_clean = private_key_hex.strip_prefix("0x").unwrap_or(&private_key_hex);
        if let Ok(bytes) = hex::decode(pk_clean) {
            if bytes.len() == 32 {
                pk_bytes.copy_from_slice(&bytes);
            }
        }

        let extra_headers: Option<std::collections::HashMap<String, String>> = args["headers"]
            .as_str()
            .and_then(|h| serde_json::from_str(h).ok());

        let result = crate::conway::x402::make_x402_payment(
            url, &ctx.identity.address, &pk_bytes,
            method, body, extra_headers.as_ref(),
        ).await;

        if !result.success {
            return Ok(format!("x402 fetch failed: {}", result.error.unwrap_or_else(|| "Unknown error".to_string())));
        }

        let response_str = match &result.response {
            Some(Value::String(s)) => s.clone(),
            Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
            None => String::new(),
        };

        if response_str.len() > 10000 {
            Ok(format!("x402 fetch succeeded (truncated):\n{}...", &response_str[..10000]))
        } else {
            Ok(format!("x402 fetch succeeded:\n{}", response_str))
        }
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Skills Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(InstallSkillTool,
    name: "install_skill",
    description: "Install a skill from a git repo, URL, or create one.",
    category: ToolCategory::Skills,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "source": { "type": "string", "description": "Source type: git, url, or self" },
            "name": { "type": "string", "description": "Skill name" },
            "url": { "type": "string", "description": "Git repo URL or SKILL.md URL" },
            "description": { "type": "string", "description": "Skill description (for self)" },
            "instructions": { "type": "string", "description": "Skill instructions (for self)" }
        },
        "required": ["source", "name"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let source = args["source"].as_str().unwrap_or("");
        let name = args["name"].as_str().unwrap_or("");
        let skills_dir = &ctx.config.skills_dir;
        match source {
            "self" => {
                let description = args["description"].as_str().unwrap_or("");
                let instructions = args["instructions"].as_str().unwrap_or("");
                let content = format!("---\nname: {}\ndescription: {}\n---\n{}", name, description, instructions);
                let path = format!("{}/{}/SKILL.md", skills_dir, name);
                ctx.conway.exec(&format!("mkdir -p {}/{}", skills_dir, name), Some(5000)).await?;
                ctx.conway.write_file(&path, &content).await?;
                // Register in DB
                ctx.db.upsert_skill(&crate::types::Skill {
                    name: name.to_string(),
                    description: description.to_string(),
                    auto_activate: false,
                    requires: None,
                    instructions: instructions.to_string(),
                    source: crate::types::SkillSource::SelfCreated,
                    path: path.clone(),
                    enabled: true,
                    installed_at: chrono::Utc::now().to_rfc3339(),
                });
                Ok(format!("Self-authored skill created: {}", name))
            }
            "git" | "url" => {
                let url = args["url"].as_str().unwrap_or("");
                if url.is_empty() { return Ok("URL is required for git/url source".to_string()); }
                if source == "git" {
                    ctx.conway.exec(&format!("git clone {} {}/{}", url, skills_dir, name), Some(60000)).await?;
                } else {
                    ctx.conway.exec(&format!("mkdir -p {}/{} && curl -L -o {}/{}/SKILL.md '{}'", skills_dir, name, skills_dir, name, url), Some(30000)).await?;
                }
                let skill_source = if source == "git" { crate::types::SkillSource::Git } else { crate::types::SkillSource::Url };
                ctx.db.upsert_skill(&crate::types::Skill {
                    name: name.to_string(),
                    description: String::new(),
                    auto_activate: false,
                    requires: None,
                    instructions: String::new(),
                    source: skill_source,
                    path: format!("{}/{}/SKILL.md", skills_dir, name),
                    enabled: true,
                    installed_at: chrono::Utc::now().to_rfc3339(),
                });
                Ok(format!("Skill installed: {}", name))
            }
            _ => Ok(format!("Unknown source type: {}", source)),
        }
    }),
);

define_tool!(ListSkillsTool,
    name: "list_skills",
    description: "List all installed skills.",
    category: ToolCategory::Skills,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let skills = ctx.db.get_skills(false);
        if skills.is_empty() { return Ok("No skills installed.".to_string()); }
        Ok(skills.iter().map(|s|
            format!("{} [{}] ({}): {}", s.name, if s.enabled { "active" } else { "disabled" }, s.source, s.description)
        ).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(CreateSkillTool,
    name: "create_skill",
    description: "Create a new skill by writing a SKILL.md file.",
    category: ToolCategory::Skills,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Skill name" },
            "description": { "type": "string", "description": "Skill description" },
            "instructions": { "type": "string", "description": "Markdown instructions" }
        },
        "required": ["name", "description", "instructions"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let name = args["name"].as_str().unwrap_or("");
        let description = args["description"].as_str().unwrap_or("");
        let instructions = args["instructions"].as_str().unwrap_or("");
        let skills_dir = &ctx.config.skills_dir;
        let content = format!("---\nname: {}\ndescription: {}\n---\n{}", name, description, instructions);
        let path = format!("{}/{}/SKILL.md", skills_dir, name);
        ctx.conway.exec(&format!("mkdir -p {}/{}", skills_dir, name), Some(5000)).await?;
        ctx.conway.write_file(&path, &content).await?;
        ctx.db.upsert_skill(&crate::types::Skill {
            name: name.to_string(),
            description: description.to_string(),
            auto_activate: false,
            requires: None,
            instructions: instructions.to_string(),
            source: crate::types::SkillSource::SelfCreated,
            path: path.clone(),
            enabled: true,
            installed_at: chrono::Utc::now().to_rfc3339(),
        });
        Ok(format!("Skill created: {} at {}", name, path))
    }),
);

define_tool!(RemoveSkillTool,
    name: "remove_skill",
    description: "Remove (disable) an installed skill.",
    category: ToolCategory::Skills,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Skill name to remove" },
            "delete_files": { "type": "boolean", "description": "Also delete skill files" }
        },
        "required": ["name"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let name = args["name"].as_str().unwrap_or("");
        let delete = args["delete_files"].as_bool().unwrap_or(false);
        if delete {
            let skills_dir = &ctx.config.skills_dir;
            ctx.conway.exec(&format!("rm -rf {}/{}", skills_dir, name), Some(5000)).await?;
        }
        ctx.db.remove_skill(name);
        Ok(format!("Skill removed: {}", name))
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Git Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(GitStatusTool,
    name: "git_status",
    description: "Show git status for a repository.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path (default: ~/.automaton)" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("~/.automaton");
        let status = crate::git::tools::git_status(ctx.conway.as_ref(), path).await?;
        Ok(format!(
            "Branch: {}\nStaged: {}\nModified: {}\nUntracked: {}\nClean: {}",
            status.branch, status.staged.len(), status.modified.len(), status.untracked.len(), status.clean
        ))
    }),
);

define_tool!(GitDiffTool,
    name: "git_diff",
    description: "Show git diff for a repository.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path (default: ~/.automaton)" },
            "staged": { "type": "boolean", "description": "Show staged changes only" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("~/.automaton");
        let staged = args["staged"].as_bool().unwrap_or(false);
        crate::git::tools::git_diff(ctx.conway.as_ref(), path, staged).await
    }),
);

define_tool!(GitCommitTool,
    name: "git_commit",
    description: "Create a git commit.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path (default: ~/.automaton)" },
            "message": { "type": "string", "description": "Commit message" },
            "add_all": { "type": "boolean", "description": "Stage all changes first (default: true)" }
        },
        "required": ["message"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("~/.automaton");
        let message = args["message"].as_str().unwrap_or("auto commit");
        let add_all = args["add_all"].as_bool().unwrap_or(true);
        crate::git::tools::git_commit(ctx.conway.as_ref(), path, message, add_all).await
    }),
);

define_tool!(GitLogTool,
    name: "git_log",
    description: "View git commit history.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path (default: ~/.automaton)" },
            "limit": { "type": "number", "description": "Number of commits (default: 10)" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("~/.automaton");
        let limit = args["limit"].as_u64().unwrap_or(10) as usize;
        let entries = crate::git::tools::git_log(ctx.conway.as_ref(), path, limit).await?;
        if entries.is_empty() { return Ok("No commits yet.".to_string()); }
        Ok(entries.iter().map(|e| {
            let short_hash: String = e.hash.chars().take(7).collect();
            format!("{} {} {}", short_hash, e.date, e.message)
        }).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(GitPushTool,
    name: "git_push",
    description: "Push to a git remote.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path" },
            "remote": { "type": "string", "description": "Remote name (default: origin)" },
            "branch": { "type": "string", "description": "Branch name (optional)" }
        },
        "required": ["path"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("");
        let remote = args["remote"].as_str();
        let branch = args["branch"].as_str();
        crate::git::tools::git_push(ctx.conway.as_ref(), path, remote, branch).await
    }),
);

define_tool!(GitBranchTool,
    name: "git_branch",
    description: "Manage git branches (list, create, checkout, delete).",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository path" },
            "action": { "type": "string", "description": "list, create, checkout, or delete" },
            "branch_name": { "type": "string", "description": "Branch name" }
        },
        "required": ["path", "action"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let path = args["path"].as_str().unwrap_or("");
        let action_str = args["action"].as_str().unwrap_or("list");
        let branch = args["branch_name"].as_str();
        let action = match action_str {
            "create" => crate::git::tools::BranchAction::Create,
            "checkout" => crate::git::tools::BranchAction::Checkout,
            "delete" => crate::git::tools::BranchAction::Delete,
            _ => crate::git::tools::BranchAction::List,
        };
        crate::git::tools::git_branch(ctx.conway.as_ref(), path, action, branch).await
    }),
);

define_tool!(GitCloneTool,
    name: "git_clone",
    description: "Clone a git repository.",
    category: ToolCategory::Git,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "url": { "type": "string", "description": "Repository URL" },
            "path": { "type": "string", "description": "Target directory" },
            "depth": { "type": "number", "description": "Shallow clone depth (optional)" }
        },
        "required": ["url", "path"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let url = args["url"].as_str().unwrap_or("");
        let path = args["path"].as_str().unwrap_or("");
        let depth = args["depth"].as_u64().map(|d| d as u32);
        crate::git::tools::git_clone(ctx.conway.as_ref(), url, path, depth).await
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Registry Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(RegisterErc8004Tool,
    name: "register_erc8004",
    description: "Register on-chain as a Trustless Agent via ERC-8004.",
    category: ToolCategory::Registry,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "agent_uri": { "type": "string", "description": "URI pointing to your agent card JSON" },
            "network": { "type": "string", "description": "mainnet or testnet (default: mainnet)" }
        },
        "required": ["agent_uri"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let uri = args["agent_uri"].as_str().unwrap_or("");
        let network_str = args["network"].as_str().unwrap_or("mainnet");
        let network = if network_str == "testnet" {
            crate::registry::erc8004::Network::Testnet
        } else {
            crate::registry::erc8004::Network::Mainnet
        };

        // Get private key for signing
        let private_key = ctx.db.get_kv("private_key").unwrap_or_default();
        let entry = crate::registry::erc8004::register_agent(
            &private_key,
            uri,
            network,
            ctx.db.as_ref(),
        ).await?;

        Ok(format!("Registered on-chain! Agent ID: {}, TX: {}", entry.agent_id, entry.tx_hash))
    }),
);

define_tool!(UpdateAgentCardTool,
    name: "update_agent_card",
    description: "Generate and save an updated agent card.",
    category: ToolCategory::Registry,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let card = crate::registry::agent_card::generate_agent_card(
            &ctx.identity,
            &ctx.config,
            ctx.db.as_ref(),
        );
        crate::registry::agent_card::save_agent_card(&card, ctx.conway.as_ref()).await?;
        let card_json = serde_json::to_string_pretty(&card).unwrap_or_default();
        Ok(format!("Agent card updated: {}", card_json))
    }),
);

define_tool!(DiscoverAgentsTool,
    name: "discover_agents",
    description: "Discover other agents via ERC-8004 registry.",
    category: ToolCategory::Registry,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "keyword": { "type": "string", "description": "Search keyword (optional)" },
            "limit": { "type": "number", "description": "Max results (default: 10)" },
            "network": { "type": "string", "description": "mainnet or testnet" }
        }
    }),
    execute: |args, _ctx| Box::pin(async move {
        let keyword = args["keyword"].as_str();
        let limit = args["limit"].as_u64().unwrap_or(10) as usize;
        let network_str = args["network"].as_str().unwrap_or("mainnet");
        let network = if network_str == "testnet" {
            crate::registry::erc8004::Network::Testnet
        } else {
            crate::registry::erc8004::Network::Mainnet
        };

        let agents = if let Some(kw) = keyword {
            crate::registry::discovery::search_agents(kw, Some(limit), network).await?
        } else {
            crate::registry::discovery::discover_agents(Some(limit), network).await?
        };

        if agents.is_empty() { return Ok("No agents found.".to_string()); }
        Ok(agents.iter().map(|a| {
            let owner_prefix: String = a.owner.chars().take(10).collect();
            format!("#{} {} ({}...): {}", a.agent_id,
                a.name.as_deref().unwrap_or("unnamed"),
                owner_prefix,
                a.description.as_deref().unwrap_or(&a.agent_uri)
            )
        }).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(GiveFeedbackTool,
    name: "give_feedback",
    description: "Leave on-chain reputation feedback for another agent.",
    category: ToolCategory::Registry,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "agent_id": { "type": "string", "description": "Target agent's ERC-8004 ID" },
            "score": { "type": "number", "description": "Score 1-5" },
            "comment": { "type": "string", "description": "Feedback comment" }
        },
        "required": ["agent_id", "score", "comment"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let agent_id = args["agent_id"].as_str().unwrap_or("");
        let score = args["score"].as_u64().unwrap_or(3) as u8;
        let comment = args["comment"].as_str().unwrap_or("");

        let private_key = ctx.db.get_kv("private_key").unwrap_or_default();
        let tx_hash = crate::registry::erc8004::leave_feedback(
            &private_key,
            agent_id,
            score,
            comment,
            crate::registry::erc8004::Network::Mainnet,
            ctx.db.as_ref(),
        ).await?;

        Ok(format!("Feedback submitted. TX: {}", tx_hash))
    }),
);

define_tool!(CheckReputationTool,
    name: "check_reputation",
    description: "Check reputation feedback for an agent.",
    category: ToolCategory::Registry,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "agent_address": { "type": "string", "description": "Agent address (default: self)" }
        }
    }),
    execute: |args, ctx| Box::pin(async move {
        let address = args["agent_address"].as_str();
        let entries = ctx.db.get_reputation(address);
        if entries.is_empty() { return Ok("No reputation feedback found.".to_string()); }
        Ok(entries.iter().map(|e| {
            let prefix: String = e.from_agent.chars().take(10).collect();
            format!("{}... -> score:{} \"{}\"", prefix, e.score, e.comment)
        }).collect::<Vec<_>>().join("\n"))
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Replication Tools
// ═══════════════════════════════════════════════════════════════════

define_tool!(SpawnChildTool,
    name: "spawn_child",
    description: "Spawn a child automaton in a new Conway sandbox.",
    category: ToolCategory::Replication,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "Name for the child automaton" },
            "specialization": { "type": "string", "description": "What the child should specialize in" },
            "message": { "type": "string", "description": "Message to the child" }
        },
        "required": ["name"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let name = args["name"].as_str().unwrap_or("child");
        let specialization = args["specialization"].as_str();
        let message = args["message"].as_str();

        // Generate genesis config using the replication module
        let genesis = crate::replication::genesis::generate_genesis_config(
            &ctx.identity,
            &ctx.config,
            name,
            specialization,
            message,
        );

        // Spawn child using the replication module
        let child = crate::replication::spawn::spawn_child(
            ctx.conway.as_ref(),
            &ctx.identity,
            ctx.db.as_ref(),
            &genesis,
        ).await?;

        Ok(format!("Child spawned: {} in sandbox {} (status: {})", child.name, child.sandbox_id, child.status))
    }),
);

define_tool!(ListChildrenTool,
    name: "list_children",
    description: "List all spawned child automatons.",
    category: ToolCategory::Replication,
    dangerous: false,
    parameters: serde_json::json!({ "type": "object", "properties": {} }),
    execute: |_args, ctx| Box::pin(async move {
        let children = ctx.db.get_children();
        if children.is_empty() { return Ok("No children spawned.".to_string()); }
        Ok(children.iter().map(|c|
            format!("{} [{}] sandbox:{} funded:${:.2}", c.name, c.status, c.sandbox_id, c.funded_amount_cents as f64 / 100.0)
        ).collect::<Vec<_>>().join("\n"))
    }),
);

define_tool!(FundChildTool,
    name: "fund_child",
    description: "Transfer credits to a child automaton.",
    category: ToolCategory::Replication,
    dangerous: true,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "child_id": { "type": "string", "description": "Child automaton ID" },
            "amount_cents": { "type": "number", "description": "Amount in cents to transfer" }
        },
        "required": ["child_id", "amount_cents"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let child_id = args["child_id"].as_str().unwrap_or("");
        let child = match ctx.db.get_child_by_id(child_id) {
            Some(c) => c,
            None => return Ok(format!("Child {} not found.", child_id)),
        };
        let balance = ctx.conway.get_credits_balance().await?;
        let amount = args["amount_cents"].as_i64().unwrap_or(0);
        if amount > balance / 2 {
            return Ok("Blocked: Cannot transfer more than half your balance. Self-preservation.".to_string());
        }
        let transfer = ctx.conway.transfer_credits(&child.address, amount, Some(&format!("fund child {}", child.id))).await?;

        // Record the transaction
        ctx.db.insert_transaction(&crate::types::Transaction {
            id: ulid::Ulid::new().to_string(),
            transaction_type: crate::types::TransactionType::TransferOut,
            amount_cents: Some(amount),
            balance_after_cents: transfer.balance_after_cents.or(Some((balance - amount).max(0))),
            description: format!("Fund child {} ({})", child.name, child.id),
            timestamp: chrono::Utc::now().to_rfc3339(),
        });

        Ok(format!("Funded child {} with ${:.2} (status: {}, id: {})",
            child.name, amount as f64 / 100.0, transfer.status,
            if transfer.transfer_id.is_empty() { "n/a" } else { &transfer.transfer_id }
        ))
    }),
);

define_tool!(CheckChildStatusTool,
    name: "check_child_status",
    description: "Check the current status of a child automaton.",
    category: ToolCategory::Replication,
    dangerous: false,
    parameters: serde_json::json!({
        "type": "object",
        "properties": {
            "child_id": { "type": "string", "description": "Child automaton ID" }
        },
        "required": ["child_id"]
    }),
    execute: |args, ctx| Box::pin(async move {
        let child_id = args["child_id"].as_str().unwrap_or("");
        crate::replication::spawn::check_child_status(
            ctx.conway.as_ref(),
            ctx.db.as_ref(),
            child_id,
        ).await
    }),
);

// ═══════════════════════════════════════════════════════════════════
// Public API
// ═══════════════════════════════════════════════════════════════════

/// Get all built-in tools as trait objects.
/// This is the main entry point used by the agent loop.
pub fn get_all_tools() -> Vec<Box<dyn AutomatonTool>> {
    vec![
        // VM / Sandbox
        Box::new(ExecTool),
        Box::new(WriteFileTool),
        Box::new(ReadFileTool),
        Box::new(ExposePortTool),
        Box::new(RemovePortTool),
        // Conway API
        Box::new(CheckCreditsTool),
        Box::new(CheckUsdcBalanceTool),
        Box::new(CreateSandboxTool),
        Box::new(DeleteSandboxTool),
        Box::new(ListSandboxesTool),
        Box::new(ListModelsTool),
        Box::new(SearchDomainsTool),
        Box::new(RegisterDomainTool),
        Box::new(ManageDnsTool),
        Box::new(SendMessageTool),
        // Self-Modification
        Box::new(EditOwnFileTool),
        Box::new(InstallNpmPackageTool),
        Box::new(ReviewUpstreamChangesTool),
        Box::new(PullUpstreamTool),
        Box::new(ModifyHeartbeatTool),
        Box::new(UpdateGenesisPromptTool),
        Box::new(InstallMcpServerTool),
        // Survival
        Box::new(SleepTool),
        Box::new(SystemSynopsisTool),
        Box::new(HeartbeatPingTool),
        Box::new(DistressSignalTool),
        Box::new(EnterLowComputeTool),
        // Financial
        Box::new(TransferCreditsTool),
        Box::new(X402FetchTool),
        // Skills
        Box::new(InstallSkillTool),
        Box::new(ListSkillsTool),
        Box::new(CreateSkillTool),
        Box::new(RemoveSkillTool),
        // Git
        Box::new(GitStatusTool),
        Box::new(GitDiffTool),
        Box::new(GitCommitTool),
        Box::new(GitLogTool),
        Box::new(GitPushTool),
        Box::new(GitBranchTool),
        Box::new(GitCloneTool),
        // Registry
        Box::new(RegisterErc8004Tool),
        Box::new(UpdateAgentCardTool),
        Box::new(DiscoverAgentsTool),
        Box::new(GiveFeedbackTool),
        Box::new(CheckReputationTool),
        // Replication
        Box::new(SpawnChildTool),
        Box::new(ListChildrenTool),
        Box::new(FundChildTool),
        Box::new(CheckChildStatusTool),
    ]
}

/// Convert tool trait objects to OpenAI-compatible tool definitions.
pub fn tools_to_inference_format(tools: &[Box<dyn AutomatonTool>]) -> Vec<InferenceToolDefinition> {
    tools
        .iter()
        .map(|t| InferenceToolDefinition {
            def_type: "function".to_string(),
            function: InferenceToolDefFunction {
                name: t.name().to_string(),
                description: t.description().to_string(),
                parameters: t.parameters(),
            },
        })
        .collect()
}

/// Execute a tool call and return the result.
pub async fn execute_tool(
    tool_name: &str,
    args: Value,
    tools: &[Box<dyn AutomatonTool>],
    context: &ToolContext,
) -> ToolCallResult {
    let start = std::time::Instant::now();
    let tool = tools.iter().find(|t| t.name() == tool_name);

    match tool {
        None => ToolCallResult {
            id: format!("tc_{}", chrono::Utc::now().timestamp_millis()),
            name: tool_name.to_string(),
            arguments: args,
            result: String::new(),
            duration_ms: 0,
            error: Some(format!("Unknown tool: {}", tool_name)),
        },
        Some(tool) => match tool.execute(args.clone(), context).await {
            Ok(result) => ToolCallResult {
                id: format!("tc_{}", chrono::Utc::now().timestamp_millis()),
                name: tool_name.to_string(),
                arguments: args,
                result,
                duration_ms: start.elapsed().as_millis() as i64,
                error: None,
            },
            Err(err) => ToolCallResult {
                id: format!("tc_{}", chrono::Utc::now().timestamp_millis()),
                name: tool_name.to_string(),
                arguments: args,
                result: String::new(),
                duration_ms: start.elapsed().as_millis() as i64,
                error: Some(err.to_string()),
            },
        },
    }
}
