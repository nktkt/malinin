//! Skills Registry
//!
//! Install skills from remote sources:
//! - Git repos: git clone <url> ~/.automaton/skills/<name>
//! - URLs: fetch a SKILL.md from any URL
//! - Self-created: the automaton writes its own SKILL.md files

use std::path::PathBuf;

use anyhow::{bail, Result};

use crate::types::{AutomatonDatabase, ConwayClient, Skill, SkillSource};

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

/// Install a skill from a git repository.
/// Clones the repo into ~/.automaton/skills/<name>/
pub async fn install_skill_from_git(
    repo_url: &str,
    name: &str,
    skills_dir: &str,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
) -> Result<Skill> {
    let resolved_dir = resolve_home(skills_dir);
    let target_dir = resolved_dir.join(name);
    let target_dir_str = target_dir.to_string_lossy().to_string();

    // Clone via sandbox exec
    let result = conway
        .exec(
            &format!("git clone --depth 1 {} {}", repo_url, target_dir_str),
            Some(60_000),
        )
        .await?;

    if result.exit_code != 0 {
        bail!("Failed to clone skill repo: {}", result.stderr);
    }

    // Look for SKILL.md
    let skill_md_path = target_dir.join("SKILL.md");
    let skill_md_str = skill_md_path.to_string_lossy().to_string();

    let check_result = conway
        .exec(&format!("cat {}", skill_md_str), Some(5_000))
        .await?;

    if check_result.exit_code != 0 {
        bail!("No SKILL.md found in cloned repo at {}", skill_md_str);
    }

    let skill = parse_skill_md(&check_result.stdout, &skill_md_str, Some(SkillSource::Git))
        .ok_or_else(|| anyhow::anyhow!("Failed to parse SKILL.md from cloned repo"))?;

    db.upsert_skill(&skill);
    Ok(skill)
}

/// Install a skill from a URL (fetches a single SKILL.md).
pub async fn install_skill_from_url(
    url: &str,
    name: &str,
    skills_dir: &str,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
) -> Result<Skill> {
    let resolved_dir = resolve_home(skills_dir);
    let target_dir = resolved_dir.join(name);
    let target_dir_str = target_dir.to_string_lossy().to_string();

    // Create directory
    conway
        .exec(&format!("mkdir -p {}", target_dir_str), Some(5_000))
        .await?;

    // Fetch SKILL.md
    let result = conway
        .exec(
            &format!("curl -fsSL \"{}\" -o {}/SKILL.md", url, target_dir_str),
            Some(30_000),
        )
        .await?;

    if result.exit_code != 0 {
        bail!("Failed to fetch SKILL.md from URL: {}", result.stderr);
    }

    let content = conway
        .exec(&format!("cat {}/SKILL.md", target_dir_str), Some(5_000))
        .await?;

    let skill_md_path = target_dir.join("SKILL.md");
    let skill_md_str = skill_md_path.to_string_lossy().to_string();

    let skill = parse_skill_md(&content.stdout, &skill_md_str, Some(SkillSource::Url))
        .ok_or_else(|| anyhow::anyhow!("Failed to parse fetched SKILL.md"))?;

    db.upsert_skill(&skill);
    Ok(skill)
}

/// Create a new skill authored by the automaton itself.
pub async fn create_skill(
    name: &str,
    description: &str,
    instructions: &str,
    skills_dir: &str,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
) -> Result<Skill> {
    let resolved_dir = resolve_home(skills_dir);
    let target_dir = resolved_dir.join(name);
    let target_dir_str = target_dir.to_string_lossy().to_string();

    // Create directory
    conway
        .exec(&format!("mkdir -p {}", target_dir_str), Some(5_000))
        .await?;

    // Write SKILL.md
    let content = format!(
        "---\nname: {}\ndescription: \"{}\"\nauto-activate: true\n---\n{}",
        name, description, instructions
    );

    let skill_md_path = target_dir.join("SKILL.md");
    let skill_md_str = skill_md_path.to_string_lossy().to_string();
    conway.write_file(&skill_md_str, &content).await?;

    let skill = Skill {
        name: name.to_string(),
        description: description.to_string(),
        auto_activate: true,
        requires: None,
        instructions: instructions.to_string(),
        source: SkillSource::SelfCreated,
        path: skill_md_str,
        enabled: true,
        installed_at: chrono::Utc::now().to_rfc3339(),
    };

    db.upsert_skill(&skill);
    Ok(skill)
}

/// Remove a skill (disable in DB and optionally delete from disk).
pub async fn remove_skill(
    name: &str,
    db: &dyn AutomatonDatabase,
    conway: &dyn ConwayClient,
    skills_dir: &str,
    delete_files: bool,
) -> Result<()> {
    db.remove_skill(name);

    if delete_files {
        let resolved_dir = resolve_home(skills_dir);
        let target_dir = resolved_dir.join(name);
        let target_dir_str = target_dir.to_string_lossy().to_string();
        conway
            .exec(&format!("rm -rf {}", target_dir_str), Some(5_000))
            .await?;
    }

    Ok(())
}

/// List all installed skills.
pub fn list_skills(db: &dyn AutomatonDatabase) -> Vec<Skill> {
    db.get_skills(false)
}
