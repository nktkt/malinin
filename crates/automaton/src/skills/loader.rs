//! Skills Loader
//!
//! Discovers and loads SKILL.md files from ~/.automaton/skills/
//! Each skill is a directory containing a SKILL.md file with
//! YAML frontmatter + Markdown instructions.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::types::{AutomatonDatabase, Skill};

use super::format::parse_skill_md;

/// Resolve ~ to home directory.
fn resolve_home(p: &str) -> PathBuf {
    if p.starts_with('~') {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        PathBuf::from(format!("{}{}", home, &p[1..]))
    } else {
        PathBuf::from(p)
    }
}

/// Scan the skills directory and load all valid SKILL.md files.
/// Returns loaded skills and syncs them to the database.
pub fn load_skills(
    skills_dir: &str,
    db: &dyn AutomatonDatabase,
) -> Vec<Skill> {
    let resolved_dir = resolve_home(skills_dir);

    if !resolved_dir.exists() {
        return db.get_skills(true);
    }

    let entries = match fs::read_dir(&resolved_dir) {
        Ok(e) => e,
        Err(_) => return db.get_skills(true),
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let skill_md_path = path.join("SKILL.md");
        if !skill_md_path.exists() {
            continue;
        }

        let content = match fs::read_to_string(&skill_md_path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        let skill_md_str = skill_md_path.to_string_lossy().to_string();
        let skill = match parse_skill_md(&content, &skill_md_str, None) {
            Some(s) => s,
            None => continue,
        };

        // Check requirements
        if !check_requirements(&skill) {
            continue;
        }

        // Check if already in DB and preserve enabled state
        let mut skill = skill;
        if let Some(existing) = db.get_skill_by_name(&skill.name) {
            skill.enabled = existing.enabled;
            skill.installed_at = existing.installed_at;
        }

        db.upsert_skill(&skill);
    }

    // Return all enabled skills (includes DB-only skills not on disk)
    db.get_skills(true)
}

/// Check if a skill's requirements are met.
pub fn check_requirements(skill: &Skill) -> bool {
    let requires = match &skill.requires {
        Some(r) => r,
        None => return true,
    };

    // Check required binaries
    if let Some(ref bins) = requires.bins {
        for bin in bins {
            let result = Command::new("which")
                .arg(bin)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();

            match result {
                Ok(status) if status.success() => {}
                _ => return false,
            }
        }
    }

    // Check required environment variables
    if let Some(ref env_vars) = requires.env {
        for var in env_vars {
            if std::env::var(var).is_err() {
                return false;
            }
        }
    }

    true
}

/// Get the active skill instructions to inject into the system prompt.
/// Only returns instructions from auto-activate skills that are enabled.
pub fn get_active_skill_instructions(skills: &[Skill]) -> String {
    let active: Vec<&Skill> = skills
        .iter()
        .filter(|s| s.enabled && s.auto_activate)
        .collect();

    if active.is_empty() {
        return String::new();
    }

    let sections: Vec<String> = active
        .iter()
        .map(|s| {
            let desc = if s.description.is_empty() {
                String::new()
            } else {
                format!("{}\n\n", s.description)
            };
            format!(
                "--- SKILL: {} ---\n{}{}\n--- END SKILL: {} ---",
                s.name, desc, s.instructions, s.name
            )
        })
        .collect();

    sections.join("\n\n")
}
