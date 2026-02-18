//! Audit Log
//!
//! Immutable append-only log of all self-modifications.
//! The creator can see everything the automaton changes about itself.

use crate::types::{AutomatonDatabase, ModificationEntry, ModificationType};

/// Log a self-modification to the audit trail.
pub fn log_modification(
    db: &dyn AutomatonDatabase,
    mod_type: ModificationType,
    description: &str,
    file_path: Option<&str>,
    diff: Option<&str>,
    reversible: Option<bool>,
) -> ModificationEntry {
    let entry = ModificationEntry {
        id: ulid::Ulid::new().to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        modification_type: mod_type,
        description: description.to_string(),
        file_path: file_path.map(|s| s.to_string()),
        diff: diff.map(|s| s.to_string()),
        reversible: reversible.unwrap_or(true),
    };

    db.insert_modification(&entry);
    entry
}

/// Get recent modifications for display or context.
pub fn get_recent_modifications(
    db: &dyn AutomatonDatabase,
    limit: Option<u32>,
) -> Vec<ModificationEntry> {
    db.get_recent_modifications(limit.unwrap_or(20))
}

/// Generate a summary of all modifications for the creator.
pub fn generate_audit_report(db: &dyn AutomatonDatabase) -> String {
    let mods = db.get_recent_modifications(100);

    if mods.is_empty() {
        return "No self-modifications recorded.".to_string();
    }

    let mut lines = vec![
        "=== SELF-MODIFICATION AUDIT LOG ===".to_string(),
        format!("Total modifications: {}", mods.len()),
        String::new(),
    ];

    for m in &mods {
        let file_suffix = m
            .file_path
            .as_ref()
            .map(|p| format!(" ({})", p))
            .unwrap_or_default();
        lines.push(format!(
            "[{}] {}: {}{}",
            m.timestamp, m.modification_type, m.description, file_suffix
        ));
    }

    lines.push("=================================".to_string());
    lines.join("\n")
}
