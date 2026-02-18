//! Automaton Database
//!
//! SQLite-backed persistent state for the automaton.
//! Uses rusqlite for synchronous, single-process access.
//! The Connection is wrapped in a Mutex to satisfy the `&self` trait methods.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

use crate::state::schema::initialize_schema;
use crate::types::*;

pub struct SqliteDatabase {
    conn: Mutex<Connection>,
}

/// Create and open a database at the given path string, with WAL mode enabled.
pub fn create_database(path: &str) -> anyhow::Result<SqliteDatabase> {
    SqliteDatabase::open(Path::new(path))
}

impl SqliteDatabase {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        // Ensure directory exists
        if let Some(dir) = db_path.parent() {
            if !dir.exists() {
                fs::create_dir_all(dir)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
                }
            }
        }

        let conn = Connection::open(db_path)?;

        // Enable WAL mode for better concurrent read performance
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        // Initialize schema (create tables and apply migrations)
        initialize_schema(&conn)?;

        Ok(SqliteDatabase {
            conn: Mutex::new(conn),
        })
    }
}

impl AutomatonDatabase for SqliteDatabase {
    // ─── Identity ────────────────────────────────────────────────

    fn get_identity(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM identity WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn set_identity(&self, key: &str, value: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO identity (key, value) VALUES (?1, ?2)",
            params![key, value],
        )
        .ok();
    }

    // ─── Turns ───────────────────────────────────────────────────

    fn insert_turn(&self, turn: &AgentTurn) {
        let tool_calls_json = serde_json::to_string(&turn.tool_calls).unwrap_or_default();
        let token_usage_json = serde_json::to_string(&turn.token_usage).unwrap_or_default();
        let state_str = turn.state.to_string();
        let input_source_str = turn.input_source.as_ref().map(|s| s.to_string());

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO turns (id, timestamp, state, input, input_source, thinking, tool_calls, token_usage, cost_cents)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                turn.id,
                turn.timestamp,
                state_str,
                turn.input,
                input_source_str,
                turn.thinking,
                tool_calls_json,
                token_usage_json,
                turn.cost_cents,
            ],
        )
        .ok();
    }

    fn get_recent_turns(&self, limit: u32) -> Vec<AgentTurn> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM turns ORDER BY timestamp DESC LIMIT ?1")
            .unwrap();
        let mut rows: Vec<AgentTurn> = stmt
            .query_map(params![limit], |row| Ok(deserialize_turn(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        rows.reverse();
        rows
    }

    fn get_turn_by_id(&self, id: &str) -> Option<AgentTurn> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT * FROM turns WHERE id = ?1", params![id], |row| {
            Ok(deserialize_turn(row))
        })
        .optional()
        .ok()
        .flatten()
    }

    fn get_turn_count(&self) -> u64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM turns", [], |row| row.get::<_, i64>(0))
            .unwrap_or(0) as u64
    }

    // ─── Tool Calls ──────────────────────────────────────────────

    fn insert_tool_call(&self, turn_id: &str, call: &ToolCallResult) {
        let args_json = serde_json::to_string(&call.arguments).unwrap_or_default();

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tool_calls (id, turn_id, name, arguments, result, duration_ms, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                call.id,
                turn_id,
                call.name,
                args_json,
                call.result,
                call.duration_ms,
                call.error,
            ],
        )
        .ok();
    }

    fn get_tool_calls_for_turn(&self, turn_id: &str) -> Vec<ToolCallResult> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM tool_calls WHERE turn_id = ?1")
            .unwrap();
        stmt.query_map(params![turn_id], |row| Ok(deserialize_tool_call(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    // ─── Heartbeat ───────────────────────────────────────────────

    fn get_heartbeat_entries(&self) -> Vec<HeartbeatEntry> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM heartbeat_entries")
            .unwrap();
        stmt.query_map([], |row| Ok(deserialize_heartbeat_entry(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    fn upsert_heartbeat_entry(&self, entry: &HeartbeatEntry) {
        let params_json = serde_json::to_string(
            &entry.params.as_ref().unwrap_or(&serde_json::Value::Object(Default::default())),
        )
        .unwrap_or_else(|_| "{}".to_string());

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO heartbeat_entries (name, schedule, task, enabled, last_run, next_run, params, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'))",
            params![
                entry.name,
                entry.schedule,
                entry.task,
                entry.enabled as i32,
                entry.last_run,
                entry.next_run,
                params_json,
            ],
        )
        .ok();
    }

    fn update_heartbeat_last_run(&self, name: &str, timestamp: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE heartbeat_entries SET last_run = ?1, updated_at = datetime('now') WHERE name = ?2",
            params![timestamp, name],
        )
        .ok();
    }

    // ─── Transactions ────────────────────────────────────────────

    fn insert_transaction(&self, txn: &Transaction) {
        let type_str = txn.transaction_type.to_string();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO transactions (id, type, amount_cents, balance_after_cents, description)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                txn.id,
                type_str,
                txn.amount_cents,
                txn.balance_after_cents,
                txn.description,
            ],
        )
        .ok();
    }

    fn get_recent_transactions(&self, limit: u32) -> Vec<Transaction> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM transactions ORDER BY created_at DESC LIMIT ?1")
            .unwrap();
        let mut rows: Vec<Transaction> = stmt
            .query_map(params![limit], |row| Ok(deserialize_transaction(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        rows.reverse();
        rows
    }

    // ─── Installed Tools ─────────────────────────────────────────

    fn get_installed_tools(&self) -> Vec<InstalledTool> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM installed_tools WHERE enabled = 1")
            .unwrap();
        stmt.query_map([], |row| Ok(deserialize_installed_tool(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    fn install_tool(&self, tool: &InstalledTool) {
        let config_json = serde_json::to_string(
            &tool.config.as_ref().unwrap_or(&serde_json::Value::Object(Default::default())),
        )
        .unwrap_or_else(|_| "{}".to_string());
        let type_str = tool.tool_type.to_string();

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO installed_tools (id, name, type, config, installed_at, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                tool.id,
                tool.name,
                type_str,
                config_json,
                tool.installed_at,
                tool.enabled as i32,
            ],
        )
        .ok();
    }

    fn remove_tool(&self, id: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE installed_tools SET enabled = 0 WHERE id = ?1",
            params![id],
        )
        .ok();
    }

    // ─── Modifications ───────────────────────────────────────────

    fn insert_modification(&self, modification: &ModificationEntry) {
        let type_str = modification.modification_type.to_string();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO modifications (id, timestamp, type, description, file_path, diff, reversible)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                modification.id,
                modification.timestamp,
                type_str,
                modification.description,
                modification.file_path,
                modification.diff,
                modification.reversible as i32,
            ],
        )
        .ok();
    }

    fn get_recent_modifications(&self, limit: u32) -> Vec<ModificationEntry> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM modifications ORDER BY timestamp DESC LIMIT ?1")
            .unwrap();
        let mut rows: Vec<ModificationEntry> = stmt
            .query_map(params![limit], |row| Ok(deserialize_modification(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        rows.reverse();
        rows
    }

    // ─── Key-Value Store ─────────────────────────────────────────

    fn get_kv(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM kv WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn set_kv(&self, key: &str, value: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO kv (key, value, updated_at) VALUES (?1, ?2, datetime('now'))",
            params![key, value],
        )
        .ok();
    }

    fn delete_kv(&self, key: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM kv WHERE key = ?1", params![key])
            .ok();
    }

    // ─── Skills ─────────────────────────────────────────────────

    fn get_skills(&self, enabled_only: bool) -> Vec<Skill> {
        let query = if enabled_only {
            "SELECT * FROM skills WHERE enabled = 1"
        } else {
            "SELECT * FROM skills"
        };
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(query).unwrap();
        stmt.query_map([], |row| Ok(deserialize_skill(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    fn get_skill_by_name(&self, name: &str) -> Option<Skill> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT * FROM skills WHERE name = ?1", params![name], |row| {
            Ok(deserialize_skill(row))
        })
        .optional()
        .ok()
        .flatten()
    }

    fn upsert_skill(&self, skill: &Skill) {
        let requires_json = serde_json::to_string(
            &skill.requires.as_ref().unwrap_or(&SkillRequirements { bins: None, env: None }),
        )
        .unwrap_or_else(|_| "{}".to_string());
        let source_str = skill.source.to_string();

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO skills (name, description, auto_activate, requires, instructions, source, path, enabled, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                skill.name,
                skill.description,
                skill.auto_activate as i32,
                requires_json,
                skill.instructions,
                source_str,
                skill.path,
                skill.enabled as i32,
                skill.installed_at,
            ],
        )
        .ok();
    }

    fn remove_skill(&self, name: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE skills SET enabled = 0 WHERE name = ?1",
            params![name],
        )
        .ok();
    }

    // ─── Children ──────────────────────────────────────────────

    fn get_children(&self) -> Vec<ChildAutomaton> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT * FROM children ORDER BY created_at DESC")
            .unwrap();
        stmt.query_map([], |row| Ok(deserialize_child(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    fn get_child_by_id(&self, id: &str) -> Option<ChildAutomaton> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM children WHERE id = ?1",
            params![id],
            |row| Ok(deserialize_child(row)),
        )
        .optional()
        .ok()
        .flatten()
    }

    fn insert_child(&self, child: &ChildAutomaton) {
        let status_str = child.status.to_string();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO children (id, name, address, sandbox_id, genesis_prompt, creator_message, funded_amount_cents, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                child.id,
                child.name,
                child.address,
                child.sandbox_id,
                child.genesis_prompt,
                child.creator_message,
                child.funded_amount_cents,
                status_str,
                child.created_at,
            ],
        )
        .ok();
    }

    fn update_child_status(&self, id: &str, status: ChildStatus) {
        let status_str = status.to_string();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE children SET status = ?1, last_checked = datetime('now') WHERE id = ?2",
            params![status_str, id],
        )
        .ok();
    }

    // ─── Registry ──────────────────────────────────────────────

    fn get_registry_entry(&self) -> Option<RegistryEntry> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT * FROM registry LIMIT 1", [], |row| {
            Ok(deserialize_registry(row))
        })
        .optional()
        .ok()
        .flatten()
    }

    fn set_registry_entry(&self, entry: &RegistryEntry) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO registry (agent_id, agent_uri, chain, contract_address, tx_hash, registered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                entry.agent_id,
                entry.agent_uri,
                entry.chain,
                entry.contract_address,
                entry.tx_hash,
                entry.registered_at,
            ],
        )
        .ok();
    }

    // ─── Reputation ────────────────────────────────────────────

    fn insert_reputation(&self, entry: &ReputationEntry) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO reputation (id, from_agent, to_agent, score, comment, tx_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                entry.id,
                entry.from_agent,
                entry.to_agent,
                entry.score,
                entry.comment,
                entry.tx_hash,
            ],
        )
        .ok();
    }

    fn get_reputation(&self, agent_address: Option<&str>) -> Vec<ReputationEntry> {
        let conn = self.conn.lock().unwrap();
        if let Some(addr) = agent_address {
            let mut stmt = conn
                .prepare(
                    "SELECT * FROM reputation WHERE to_agent = ?1 ORDER BY created_at DESC",
                )
                .unwrap();
            stmt.query_map(params![addr], |row| Ok(deserialize_reputation(row)))
                .unwrap()
                .filter_map(|r| r.ok())
                .collect()
        } else {
            let mut stmt = conn
                .prepare("SELECT * FROM reputation ORDER BY created_at DESC")
                .unwrap();
            stmt.query_map([], |row| Ok(deserialize_reputation(row)))
                .unwrap()
                .filter_map(|r| r.ok())
                .collect()
        }
    }

    // ─── Inbox Messages ──────────────────────────────────────────

    fn insert_inbox_message(&self, msg: &InboxMessage) {
        let received_at = if msg.created_at.is_empty() {
            chrono::Utc::now().to_rfc3339()
        } else {
            msg.created_at.clone()
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO inbox_messages (id, from_address, content, received_at, reply_to)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                msg.id,
                msg.from,
                msg.content,
                received_at,
                msg.reply_to,
            ],
        )
        .ok();
    }

    fn get_unprocessed_inbox_messages(&self, limit: u32) -> Vec<InboxMessage> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT * FROM inbox_messages WHERE processed_at IS NULL ORDER BY received_at ASC LIMIT ?1",
            )
            .unwrap();
        stmt.query_map(params![limit], |row| Ok(deserialize_inbox_message(row)))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
    }

    fn mark_inbox_message_processed(&self, id: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE inbox_messages SET processed_at = datetime('now') WHERE id = ?1",
            params![id],
        )
        .ok();
    }

    // ─── Agent State ─────────────────────────────────────────────

    fn get_agent_state(&self) -> AgentState {
        self.get_kv("agent_state")
            .and_then(|s| s.parse().ok())
            .unwrap_or(AgentState::Setup)
    }

    fn set_agent_state(&self, state: AgentState) {
        self.set_kv("agent_state", &state.to_string());
    }

    // ─── Close ───────────────────────────────────────────────────

    fn close(&self) {
        // rusqlite Connection is dropped when SqliteDatabase is dropped.
        // This is a no-op for compatibility with the trait interface.
    }
}

// ─── Deserializers ─────────────────────────────────────────────

fn deserialize_turn(row: &rusqlite::Row) -> AgentTurn {
    let state_str: String = row.get("state").unwrap_or_default();
    let input_source_str: Option<String> = row.get("input_source").ok().flatten();
    let tool_calls_str: String = row.get("tool_calls").unwrap_or_else(|_| "[]".to_string());
    let token_usage_str: String = row.get("token_usage").unwrap_or_else(|_| "{}".to_string());

    AgentTurn {
        id: row.get("id").unwrap_or_default(),
        timestamp: row.get("timestamp").unwrap_or_default(),
        state: state_str.parse().unwrap_or(AgentState::Setup),
        input: row.get("input").ok().flatten(),
        input_source: input_source_str.and_then(|s| s.parse().ok()),
        thinking: row.get("thinking").unwrap_or_default(),
        tool_calls: serde_json::from_str(&tool_calls_str).unwrap_or_default(),
        token_usage: serde_json::from_str(&token_usage_str).unwrap_or_default(),
        cost_cents: row.get("cost_cents").unwrap_or(0.0),
    }
}

fn deserialize_tool_call(row: &rusqlite::Row) -> ToolCallResult {
    let args_str: String = row.get("arguments").unwrap_or_else(|_| "{}".to_string());

    ToolCallResult {
        id: row.get("id").unwrap_or_default(),
        name: row.get("name").unwrap_or_default(),
        arguments: serde_json::from_str(&args_str).unwrap_or_default(),
        result: row.get("result").unwrap_or_default(),
        duration_ms: row.get("duration_ms").unwrap_or(0),
        error: row.get("error").ok().flatten(),
    }
}

fn deserialize_heartbeat_entry(row: &rusqlite::Row) -> HeartbeatEntry {
    let params_str: String = row.get("params").unwrap_or_else(|_| "{}".to_string());
    let enabled: i32 = row.get("enabled").unwrap_or(1);

    HeartbeatEntry {
        name: row.get("name").unwrap_or_default(),
        schedule: row.get("schedule").unwrap_or_default(),
        task: row.get("task").unwrap_or_default(),
        enabled: enabled != 0,
        last_run: row.get("last_run").ok().flatten(),
        next_run: row.get("next_run").ok().flatten(),
        params: serde_json::from_str(&params_str).ok(),
    }
}

fn deserialize_transaction(row: &rusqlite::Row) -> Transaction {
    let type_str: String = row.get("type").unwrap_or_default();

    Transaction {
        id: row.get("id").unwrap_or_default(),
        transaction_type: type_str.parse().unwrap_or(TransactionType::CreditCheck),
        amount_cents: row.get("amount_cents").ok().flatten(),
        balance_after_cents: row.get("balance_after_cents").ok().flatten(),
        description: row.get("description").unwrap_or_default(),
        timestamp: row.get("created_at").unwrap_or_default(),
    }
}

fn deserialize_installed_tool(row: &rusqlite::Row) -> InstalledTool {
    let config_str: String = row.get("config").unwrap_or_else(|_| "{}".to_string());
    let type_str: String = row.get("type").unwrap_or_default();
    let enabled: i32 = row.get("enabled").unwrap_or(1);

    InstalledTool {
        id: row.get("id").unwrap_or_default(),
        name: row.get("name").unwrap_or_default(),
        tool_type: type_str.parse().unwrap_or(ToolType::Builtin),
        config: serde_json::from_str(&config_str).ok(),
        installed_at: row.get("installed_at").unwrap_or_default(),
        enabled: enabled != 0,
    }
}

fn deserialize_modification(row: &rusqlite::Row) -> ModificationEntry {
    let type_str: String = row.get("type").unwrap_or_default();
    let reversible: i32 = row.get("reversible").unwrap_or(1);

    ModificationEntry {
        id: row.get("id").unwrap_or_default(),
        timestamp: row.get("timestamp").unwrap_or_default(),
        modification_type: type_str.parse().unwrap_or(ModificationType::CodeEdit),
        description: row.get("description").unwrap_or_default(),
        file_path: row.get("file_path").ok().flatten(),
        diff: row.get("diff").ok().flatten(),
        reversible: reversible != 0,
    }
}

fn deserialize_skill(row: &rusqlite::Row) -> Skill {
    let requires_str: String = row.get("requires").unwrap_or_else(|_| "{}".to_string());
    let source_str: String = row.get("source").unwrap_or_default();
    let auto_activate: i32 = row.get("auto_activate").unwrap_or(1);
    let enabled: i32 = row.get("enabled").unwrap_or(1);

    Skill {
        name: row.get("name").unwrap_or_default(),
        description: row.get("description").unwrap_or_default(),
        auto_activate: auto_activate != 0,
        requires: serde_json::from_str(&requires_str).ok(),
        instructions: row.get("instructions").unwrap_or_default(),
        source: source_str.parse().unwrap_or(SkillSource::Builtin),
        path: row.get("path").unwrap_or_default(),
        enabled: enabled != 0,
        installed_at: row.get("installed_at").unwrap_or_default(),
    }
}

fn deserialize_child(row: &rusqlite::Row) -> ChildAutomaton {
    let status_str: String = row.get("status").unwrap_or_default();

    ChildAutomaton {
        id: row.get("id").unwrap_or_default(),
        name: row.get("name").unwrap_or_default(),
        address: row.get("address").unwrap_or_default(),
        sandbox_id: row.get("sandbox_id").unwrap_or_default(),
        genesis_prompt: row.get("genesis_prompt").unwrap_or_default(),
        creator_message: row.get("creator_message").ok().flatten(),
        funded_amount_cents: row.get("funded_amount_cents").unwrap_or(0),
        status: status_str.parse().unwrap_or(ChildStatus::Unknown),
        created_at: row.get("created_at").unwrap_or_default(),
        last_checked: row.get("last_checked").ok().flatten(),
    }
}

fn deserialize_registry(row: &rusqlite::Row) -> RegistryEntry {
    RegistryEntry {
        agent_id: row.get("agent_id").unwrap_or_default(),
        agent_uri: row.get("agent_uri").unwrap_or_default(),
        chain: row.get("chain").unwrap_or_default(),
        contract_address: row.get("contract_address").unwrap_or_default(),
        tx_hash: row.get("tx_hash").unwrap_or_default(),
        registered_at: row.get("registered_at").unwrap_or_default(),
    }
}

fn deserialize_inbox_message(row: &rusqlite::Row) -> InboxMessage {
    let received_at: String = row.get("received_at").unwrap_or_default();

    InboxMessage {
        id: row.get("id").unwrap_or_default(),
        from: row.get("from_address").unwrap_or_default(),
        to: String::new(),
        content: row.get("content").unwrap_or_default(),
        signed_at: received_at.clone(),
        created_at: received_at,
        reply_to: row.get("reply_to").ok().flatten(),
    }
}

fn deserialize_reputation(row: &rusqlite::Row) -> ReputationEntry {
    ReputationEntry {
        id: row.get("id").unwrap_or_default(),
        from_agent: row.get("from_agent").unwrap_or_default(),
        to_agent: row.get("to_agent").unwrap_or_default(),
        score: row.get("score").unwrap_or(0),
        comment: row.get("comment").unwrap_or_default(),
        tx_hash: row.get("tx_hash").ok().flatten(),
        timestamp: row.get("created_at").unwrap_or_default(),
    }
}
