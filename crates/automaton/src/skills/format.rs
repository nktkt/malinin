//! SKILL.md Parser
//!
//! Parses SKILL.md files with YAML frontmatter + Markdown body
//! into structured skill definitions.
//! Follows the SKILL.md convention (OpenClaw/Anthropic format).

use crate::types::{Skill, SkillFrontmatter, SkillRequirements, SkillSource};

/// Parse a SKILL.md file content into frontmatter + body.
/// Handles YAML frontmatter delimited by --- markers.
pub fn parse_skill_md(
    content: &str,
    file_path: &str,
    source: Option<SkillSource>,
) -> Option<Skill> {
    let source = source.unwrap_or(SkillSource::Builtin);
    let trimmed = content.trim();

    if !trimmed.starts_with("---") {
        // No frontmatter -- treat entire content as instructions
        // with a name derived from the directory
        let name = extract_name_from_path(file_path);
        return Some(Skill {
            name,
            description: String::new(),
            auto_activate: true,
            requires: None,
            instructions: trimmed.to_string(),
            source,
            path: file_path.to_string(),
            enabled: true,
            installed_at: chrono::Utc::now().to_rfc3339(),
        });
    }

    // Find the closing ---
    let end_index = trimmed[3..].find("---")?;
    let end_index = end_index + 3; // offset from start of trimmed

    let frontmatter_raw = trimmed[3..end_index].trim();
    let body = trimmed[end_index + 3..].trim();

    // Parse YAML frontmatter manually (avoid requiring heavy YAML parser at runtime)
    let frontmatter = parse_yaml_frontmatter(frontmatter_raw)?;

    Some(Skill {
        name: if frontmatter.name.is_empty() {
            extract_name_from_path(file_path)
        } else {
            frontmatter.name
        },
        description: frontmatter.description,
        auto_activate: frontmatter.auto_activate.unwrap_or(true),
        requires: frontmatter.requires,
        instructions: body.to_string(),
        source,
        path: file_path.to_string(),
        enabled: true,
        installed_at: chrono::Utc::now().to_rfc3339(),
    })
}

/// Parse simple YAML frontmatter without a full YAML parser.
/// Handles the subset used by SKILL.md files.
pub fn parse_yaml_frontmatter(raw: &str) -> Option<SkillFrontmatter> {
    let mut result = SkillFrontmatter {
        name: String::new(),
        description: String::new(),
        auto_activate: None,
        requires: None,
    };

    let mut _current_key = String::new();
    let mut in_list = false;
    let mut list_key = String::new();
    let mut requires = SkillRequirements {
        bins: None,
        env: None,
    };
    let mut in_requires = false;

    for line in raw.lines() {
        let trimmed_line = line.trim();
        if trimmed_line.is_empty() || trimmed_line.starts_with('#') {
            continue;
        }

        // Check for list items
        if trimmed_line.starts_with("- ") && in_list {
            let value = trimmed_line[2..]
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();

            if list_key == "requires.bins" {
                requires
                    .bins
                    .get_or_insert_with(Vec::new)
                    .push(value);
            } else if list_key == "requires.env" {
                requires
                    .env
                    .get_or_insert_with(Vec::new)
                    .push(value);
            }
            continue;
        }

        // Check for key: value
        let colon_index = match trimmed_line.find(':') {
            Some(i) => i,
            None => continue,
        };

        let key = trimmed_line[..colon_index].trim();
        let value = trimmed_line[colon_index + 1..].trim();

        if key == "requires" {
            in_requires = true;
            _current_key = "requires".to_string();
            in_list = false;
            continue;
        }

        if in_requires && line.starts_with("  ") {
            // Nested under requires
            let nested_key = key.trim();
            if value.is_empty() {
                // Start of list
                in_list = true;
                list_key = format!("requires.{}", nested_key);
                if nested_key == "bins" {
                    requires.bins = Some(Vec::new());
                } else if nested_key == "env" {
                    requires.env = Some(Vec::new());
                }
            } else if value.starts_with('[') && value.ends_with(']') {
                // Inline list: [item1, item2]
                let items: Vec<String> = value[1..value.len() - 1]
                    .split(',')
                    .map(|s| {
                        s.trim()
                            .trim_matches('"')
                            .trim_matches('\'')
                            .to_string()
                    })
                    .collect();
                if nested_key == "bins" {
                    requires.bins = Some(items);
                } else if nested_key == "env" {
                    requires.env = Some(items);
                }
            }
            continue;
        }

        in_list = false;
        in_requires = false;
        _current_key = key.to_string();

        if value.is_empty() {
            continue;
        }

        // Parse value
        match key {
            "name" => {
                result.name = value
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
            }
            "description" => {
                result.description = value
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
            }
            "auto-activate" => {
                result.auto_activate = Some(value == "true");
            }
            _ => {}
        }
    }

    // Attach requires if any fields were set
    if requires.bins.is_some() || requires.env.is_some() {
        result.requires = Some(requires);
    }

    Some(result)
}

/// Extract a skill name from a file path.
pub fn extract_name_from_path(file_path: &str) -> String {
    // Extract skill name from path like ~/.automaton/skills/web-scraper/SKILL.md
    let parts: Vec<&str> = file_path.split('/').collect();
    let skill_md_index = parts
        .iter()
        .position(|p| p.eq_ignore_ascii_case("skill.md"));

    if let Some(idx) = skill_md_index {
        if idx > 0 {
            return parts[idx - 1].to_string();
        }
    }

    // Fallback: strip .md extension from filename
    parts
        .last()
        .unwrap_or(&"unknown")
        .trim_end_matches(".md")
        .trim_end_matches(".MD")
        .to_string()
}
