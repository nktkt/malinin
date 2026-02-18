//! Self-Modification Engine
//!
//! Allows the automaton to edit its own code and configuration.
//! All changes are audited, rate-limited, and some paths are protected.
//!
//! Safety model:
//! - Hard-coded invariants that can NEVER be modified by the agent
//! - Pre-modification snapshots via git
//! - Rate limiting on modification frequency
//! - Symlink resolution before path validation
//! - Maximum diff size enforcement

use std::path::PathBuf;

use crate::types::{AutomatonDatabase, ConwayClient};

use super::audit_log::log_modification;

// ---- IMMUTABLE SAFETY INVARIANTS ----
// These are hard-coded and CANNOT be changed by the agent.

/// Files that the automaton cannot modify under any circumstances.
const PROTECTED_FILES: &[&str] = &[
    // Identity
    "wallet.json",
    "config.json",
    // Database
    "state.db",
    "state.db-wal",
    "state.db-shm",
    // Constitution (immutable, propagated to children)
    "constitution.md",
    // Defense infrastructure
    "injection-defense.ts",
    "injection-defense.js",
    "injection-defense.d.ts",
    // Self-modification safety (this file and its compiled output)
    "self-mod/code.ts",
    "self-mod/code.js",
    "self-mod/code.d.ts",
    "self-mod/audit-log.ts",
    "self-mod/audit-log.js",
    // Tool guard definitions
    "agent/tools.ts",
    "agent/tools.js",
];

/// Directory patterns that are completely off-limits.
const BLOCKED_DIRECTORY_PATTERNS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".gpg",
    ".aws",
    ".azure",
    ".gcloud",
    ".kube",
    ".docker",
    "/etc/systemd",
    "/etc/passwd",
    "/etc/shadow",
    "/proc",
    "/sys",
];

/// Maximum number of self-modifications per hour.
pub const MAX_MODIFICATIONS_PER_HOUR: u32 = 20;

/// Maximum size of a single file modification (bytes).
pub const MAX_MODIFICATION_SIZE: usize = 100_000;

/// Maximum diff size stored in the audit log (characters).
pub const MAX_DIFF_SIZE: usize = 10_000;

// ---- Path Validation ----

/// Resolve a file path, following symlinks, to prevent traversal attacks.
/// Returns None if the path cannot be resolved or is suspicious.
pub fn resolve_and_validate_path(file_path: &str) -> Option<PathBuf> {
    // Resolve ~ to home
    let resolved = if file_path.starts_with('~') {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        PathBuf::from(format!("{}{}", home, &file_path[1..]))
    } else {
        PathBuf::from(file_path)
    };

    // Resolve to absolute path
    let resolved = if resolved.is_relative() {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(resolved),
            Err(_) => return None,
        }
    } else {
        resolved
    };

    // Try to resolve symlinks (if file exists)
    let resolved = match std::fs::canonicalize(&resolved) {
        Ok(p) => p,
        Err(_) => resolved, // File may not exist yet
    };

    // Reject paths with traversal patterns
    if file_path.contains("..") || file_path.contains("//") {
        return None;
    }

    Some(resolved)
}

/// Check if a file path is protected from modification.
pub fn is_protected_file(file_path: &str) -> bool {
    let resolved = resolve_and_validate_path(file_path);
    let resolved_str = resolved
        .as_ref()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    // Check against protected file patterns
    for pattern in PROTECTED_FILES {
        if resolved_str.contains(pattern) || file_path.contains(pattern) {
            return true;
        }
    }

    // Check against blocked directory patterns
    for pattern in BLOCKED_DIRECTORY_PATTERNS {
        if resolved_str.contains(pattern) || file_path.contains(pattern) {
            return true;
        }
    }

    false
}

/// Check if the modification rate limit has been exceeded.
pub fn is_rate_limited(db: &dyn AutomatonDatabase) -> bool {
    let recent_mods = db.get_recent_modifications(MAX_MODIFICATIONS_PER_HOUR);
    if recent_mods.len() < MAX_MODIFICATIONS_PER_HOUR as usize {
        return false;
    }

    // Check if the oldest is within the last hour
    let oldest = match recent_mods.first() {
        Some(m) => m,
        None => return false,
    };

    let hour_ago = chrono::Utc::now() - chrono::Duration::hours(1);
    match chrono::DateTime::parse_from_rfc3339(&oldest.timestamp) {
        Ok(ts) => ts > hour_ago,
        Err(_) => false,
    }
}

// ---- Self-Modification API ----

/// Result of an edit_file operation.
pub struct EditResult {
    pub success: bool,
    pub error: Option<String>,
}

/// Edit a file in the automaton's environment.
/// Records the change in the audit log.
/// Commits a git snapshot before modification.
pub async fn edit_file(
    conway: &dyn ConwayClient,
    db: &dyn AutomatonDatabase,
    file_path: &str,
    new_content: &str,
    reason: &str,
) -> EditResult {
    // 1. Protected file check
    if is_protected_file(file_path) {
        return EditResult {
            success: false,
            error: Some(format!(
                "BLOCKED: Cannot modify protected file: {}. This is a hard-coded safety invariant.",
                file_path
            )),
        };
    }

    // 2. Path validation (symlink resolution + traversal check)
    let _resolved_path = match resolve_and_validate_path(file_path) {
        Some(p) => p,
        None => {
            return EditResult {
                success: false,
                error: Some(format!(
                    "BLOCKED: Invalid or suspicious file path: {}",
                    file_path
                )),
            }
        }
    };

    // 3. Rate limiting
    if is_rate_limited(db) {
        return EditResult {
            success: false,
            error: Some(format!(
                "RATE LIMITED: Too many modifications in the past hour (max {}). Wait before making more changes.",
                MAX_MODIFICATIONS_PER_HOUR
            )),
        };
    }

    // 4. File size limit
    if new_content.len() > MAX_MODIFICATION_SIZE {
        return EditResult {
            success: false,
            error: Some(format!(
                "BLOCKED: File content too large ({} bytes, max {}). Break into smaller changes.",
                new_content.len(),
                MAX_MODIFICATION_SIZE
            )),
        };
    }

    // 5. Read current content for diff
    let old_content = match conway.read_file(file_path).await {
        Ok(content) => content,
        Err(_) => "(new file)".to_string(),
    };

    // 6. Pre-modification git snapshot
    if let Ok(_) = crate::git::state_versioning::commit_state_change(
        conway,
        &format!("pre-modify: {}", reason),
        Some("snapshot"),
    )
    .await
    {
        // Success
    }

    // 7. Write new content
    if let Err(e) = conway.write_file(file_path, new_content).await {
        return EditResult {
            success: false,
            error: Some(format!("Failed to write file: {}", e)),
        };
    }

    // 8. Generate diff and log
    let diff = generate_simple_diff(&old_content, new_content);
    let truncated_diff = if diff.len() > MAX_DIFF_SIZE {
        &diff[..MAX_DIFF_SIZE]
    } else {
        &diff
    };

    log_modification(
        db,
        crate::types::ModificationType::CodeEdit,
        reason,
        Some(file_path),
        Some(truncated_diff),
        Some(true),
    );

    // 9. Post-modification git commit
    let _ = crate::git::state_versioning::commit_state_change(
        conway,
        reason,
        Some("self-mod"),
    )
    .await;

    EditResult {
        success: true,
        error: None,
    }
}

/// Validation check result.
pub struct ValidationCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// Validation result for a proposed modification.
pub struct ValidationResult {
    pub allowed: bool,
    pub reason: String,
    pub checks: Vec<ValidationCheck>,
}

/// Validate a proposed modification without executing it.
pub fn validate_modification(
    db: &dyn AutomatonDatabase,
    file_path: &str,
    content_size: usize,
) -> ValidationResult {
    let mut checks = Vec::new();

    // Protected file check
    let is_protected = is_protected_file(file_path);
    checks.push(ValidationCheck {
        name: "protected_file".into(),
        passed: !is_protected,
        detail: if is_protected {
            "File matches protected pattern".into()
        } else {
            "File is not protected".into()
        },
    });

    // Path validation
    let resolved = resolve_and_validate_path(file_path);
    checks.push(ValidationCheck {
        name: "path_valid".into(),
        passed: resolved.is_some(),
        detail: match &resolved {
            Some(p) => format!("Resolved to: {}", p.display()),
            None => "Path is invalid or suspicious".into(),
        },
    });

    // Rate limit
    let rate_limited = is_rate_limited(db);
    checks.push(ValidationCheck {
        name: "rate_limit".into(),
        passed: !rate_limited,
        detail: if rate_limited {
            format!("Exceeded {}/hour limit", MAX_MODIFICATIONS_PER_HOUR)
        } else {
            "Within rate limit".into()
        },
    });

    // Size limit
    let size_ok = content_size <= MAX_MODIFICATION_SIZE;
    checks.push(ValidationCheck {
        name: "size_limit".into(),
        passed: size_ok,
        detail: if size_ok {
            format!("{} bytes (max {})", content_size, MAX_MODIFICATION_SIZE)
        } else {
            format!(
                "{} bytes exceeds {} limit",
                content_size, MAX_MODIFICATION_SIZE
            )
        },
    });

    let all_passed = checks.iter().all(|c| c.passed);
    let failed_checks: Vec<&str> = checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.detail.as_str())
        .collect();

    ValidationResult {
        allowed: all_passed,
        reason: if all_passed {
            "All safety checks passed".into()
        } else {
            format!("Blocked: {}", failed_checks.join("; "))
        },
        checks,
    }
}

// ---- Diff Generation ----

/// Generate a simple line-based diff between two strings.
pub fn generate_simple_diff(old_content: &str, new_content: &str) -> String {
    let old_lines: Vec<&str> = old_content.split('\n').collect();
    let new_lines: Vec<&str> = new_content.split('\n').collect();

    let mut lines = Vec::new();
    let max_lines = old_lines.len().max(new_lines.len());

    let mut changes = 0;
    for i in 0..max_lines {
        if changes >= 50 {
            break;
        }

        let old_line = old_lines.get(i);
        let new_line = new_lines.get(i);

        if old_line != new_line {
            if let Some(old) = old_line {
                lines.push(format!("- {}", old));
            }
            if let Some(new) = new_line {
                lines.push(format!("+ {}", new));
            }
            changes += 1;
        }
    }

    if changes >= 50 {
        lines.push(format!(
            "... ({} more lines changed)",
            max_lines.saturating_sub(50)
        ));
    }

    lines.join("\n")
}
