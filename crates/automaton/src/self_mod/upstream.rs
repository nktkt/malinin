//! Upstream Awareness
//!
//! Helpers for the automaton to know its own git origin,
//! detect new upstream commits, and review diffs.
//! All git commands run locally via std::process::Command (not sandbox API).

use anyhow::{Context, Result};
use std::process::Command;

/// Run a git command locally and return trimmed stdout.
fn git(cmd: &str) -> Result<String> {
    let repo_root =
        std::env::current_dir().context("Failed to get current directory")?;

    let output = Command::new("sh")
        .arg("-c")
        .arg(format!("git {}", cmd))
        .current_dir(&repo_root)
        .output()
        .context("Failed to execute git command")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("git {} failed: {}", cmd, stderr.trim());
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(stdout)
}

/// Repository info.
pub struct RepoInfo {
    pub origin_url: String,
    pub branch: String,
    pub head_hash: String,
    pub head_message: String,
}

/// Return origin URL (credentials stripped), current branch, and HEAD info.
pub fn get_repo_info() -> Result<RepoInfo> {
    let raw_url = git("config --get remote.origin.url")?;
    // Strip embedded credentials (https://user:token@host/... -> https://host/...)
    let origin_url = regex::Regex::new(r"//[^@]+@")
        .unwrap()
        .replace(&raw_url, "//")
        .to_string();

    let branch = git("rev-parse --abbrev-ref HEAD")?;
    let head_line = git(r#"log -1 --format="%h %s""#)?;
    let mut parts = head_line.splitn(2, ' ');
    let head_hash = parts.next().unwrap_or("").to_string();
    let head_message = parts.next().unwrap_or("").to_string();

    Ok(RepoInfo {
        origin_url,
        branch,
        head_hash,
        head_message,
    })
}

/// Upstream commit info.
pub struct UpstreamCommit {
    pub hash: String,
    pub message: String,
}

/// Upstream status.
pub struct UpstreamStatus {
    pub behind: usize,
    pub commits: Vec<UpstreamCommit>,
}

/// Fetch origin and report how many commits we're behind.
pub fn check_upstream() -> Result<UpstreamStatus> {
    git("fetch origin main --quiet")?;
    let log = git("log HEAD..origin/main --oneline")?;

    if log.is_empty() {
        return Ok(UpstreamStatus {
            behind: 0,
            commits: vec![],
        });
    }

    let commits: Vec<UpstreamCommit> = log
        .lines()
        .map(|line| {
            let mut parts = line.splitn(2, ' ');
            let hash = parts.next().unwrap_or("").to_string();
            let message = parts.next().unwrap_or("").to_string();
            UpstreamCommit { hash, message }
        })
        .collect();

    let behind = commits.len();
    Ok(UpstreamStatus { behind, commits })
}

/// Upstream diff entry.
pub struct UpstreamDiff {
    pub hash: String,
    pub message: String,
    pub author: String,
    pub diff: String,
}

/// Return per-commit diffs for every commit ahead of HEAD on origin/main.
pub fn get_upstream_diffs() -> Result<Vec<UpstreamDiff>> {
    let log = git(r#"log HEAD..origin/main --format="%H %an|||%s""#)?;
    if log.is_empty() {
        return Ok(vec![]);
    }

    let mut diffs = Vec::new();

    for line in log.lines() {
        let parts: Vec<&str> = line.splitn(2, "|||").collect();
        if parts.len() < 2 {
            continue;
        }

        let hash_and_author = parts[0];
        let message = parts[1].to_string();

        let mut ha_parts = hash_and_author.splitn(2, ' ');
        let hash = ha_parts.next().unwrap_or("").to_string();
        let author = ha_parts.next().unwrap_or("").to_string();

        let diff = match git(&format!("diff {}~1..{}", hash, hash)) {
            Ok(d) => d,
            Err(_) => {
                // First commit in the range may not have a parent
                git(&format!("show {} --format=\"\" --stat", hash))
                    .unwrap_or_default()
            }
        };

        diffs.push(UpstreamDiff {
            hash: hash[..hash.len().min(12)].to_string(),
            message,
            author,
            diff,
        });
    }

    Ok(diffs)
}
