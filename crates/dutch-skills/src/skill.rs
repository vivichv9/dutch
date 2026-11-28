use std::fmt;
use std::path::{Path, PathBuf};

use yaml_rust2::YamlLoader;
use yaml_rust2::yaml::Yaml;

use crate::SkillsError;

/// Canonical skill file name.
pub const SKILL_MD_FILE: &str = "SKILL.md";

/// Stable identifier of a skill, taken from the frontmatter `name` field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SkillId(String);

impl SkillId {
    /// Parses and validates a skill identifier.
    ///
    /// # Errors
    ///
    /// Returns [`SkillsError::InvalidSkillId`] when the value is empty, longer
    /// than 128 bytes, equals `.`/`..`, or contains control characters or path
    /// separators.
    pub fn parse(value: impl Into<String>) -> Result<Self, SkillsError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 128
            && value != "."
            && value != ".."
            && !value.contains('/')
            && !value.contains('\\')
            && value.chars().all(|c| !c.is_control());
        if valid {
            Ok(Self(value))
        } else {
            Err(SkillsError::InvalidSkillId(value))
        }
    }

    /// Returns the identifier as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SkillId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a skill was loaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    /// `~/.config/dutch/skills/<name>/SKILL.md`.
    Global,
    /// `.dutch/skills/<name>/SKILL.md` in a trusted project.
    Local,
}

/// Compact index entry for progressive disclosure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDescriptor {
    /// Skill identifier.
    pub id: SkillId,
    /// Short description used in the compact index.
    pub description: String,
    /// Optional trigger words.
    pub triggers: Vec<String>,
    /// Global or local source.
    pub source: SkillSource,
    /// Path to the `SKILL.md` file.
    pub path: PathBuf,
}

/// A fully loaded skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// Compact descriptor.
    pub descriptor: SkillDescriptor,
    /// Full instruction body below the frontmatter.
    pub body: String,
}

pub(crate) fn parse_skill_file(
    path: &Path,
    content: &str,
    source: SkillSource,
) -> Result<Skill, SkillsError> {
    let (frontmatter, body) =
        split_frontmatter(content).ok_or_else(|| SkillsError::InvalidSkill {
            path: path.to_path_buf(),
            message: "missing YAML frontmatter delimited by `---`".to_string(),
        })?;

    let documents =
        YamlLoader::load_from_str(&frontmatter).map_err(|error| SkillsError::InvalidSkill {
            path: path.to_path_buf(),
            message: format!("invalid YAML frontmatter: {error}"),
        })?;
    let document = documents.first().ok_or_else(|| SkillsError::InvalidSkill {
        path: path.to_path_buf(),
        message: "empty YAML frontmatter".to_string(),
    })?;

    let name = document["name"]
        .as_str()
        .ok_or_else(|| SkillsError::InvalidSkill {
            path: path.to_path_buf(),
            message: "frontmatter field `name` must be a non-empty string".to_string(),
        })?;
    let description =
        document["description"]
            .as_str()
            .ok_or_else(|| SkillsError::InvalidSkill {
                path: path.to_path_buf(),
                message: "frontmatter field `description` must be a non-empty string".to_string(),
            })?;
    if description.trim().is_empty() {
        return Err(SkillsError::InvalidSkill {
            path: path.to_path_buf(),
            message: "frontmatter field `description` must not be empty".to_string(),
        });
    }

    let triggers =
        parse_triggers(&document["triggers"]).map_err(|message| SkillsError::InvalidSkill {
            path: path.to_path_buf(),
            message,
        })?;

    Ok(Skill {
        descriptor: SkillDescriptor {
            id: SkillId::parse(name)?,
            description: description.to_string(),
            triggers,
            source,
            path: path.to_path_buf(),
        },
        body: body.trim_matches(['\r', '\n']).to_string(),
    })
}

fn split_frontmatter(content: &str) -> Option<(String, String)> {
    let mut lines = content.lines();
    let first = lines.next()?.trim_end_matches(['\r', '\n']);
    if first != "---" {
        return None;
    }

    let mut frontmatter = String::new();
    let mut body = String::new();
    let mut closed = false;

    for line in lines {
        if closed {
            body.push_str(line);
            body.push('\n');
        } else {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed == "---" {
                closed = true;
                continue;
            }
            frontmatter.push_str(line);
            frontmatter.push('\n');
        }
    }

    if closed {
        Some((frontmatter, body))
    } else {
        None
    }
}

fn parse_triggers(value: &Yaml) -> Result<Vec<String>, String> {
    if value.is_badvalue() || matches!(value, Yaml::Null) {
        return Ok(Vec::new());
    }

    if let Some(items) = value.as_vec() {
        let mut triggers = Vec::with_capacity(items.len());
        for item in items {
            let trigger = item
                .as_str()
                .ok_or_else(|| "triggers must be an array of strings".to_string())?;
            if trigger.trim().is_empty() {
                return Err("triggers must not contain empty strings".to_string());
            }
            triggers.push(trigger.to_string());
        }
        return Ok(triggers);
    }

    if let Some(trigger) = value.as_str() {
        if trigger.trim().is_empty() {
            return Err("triggers must not be empty".to_string());
        }
        return Ok(vec![trigger.to_string()]);
    }

    Err("triggers must be an array of strings or a single string".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_id_rejects_path_separators() {
        assert!(SkillId::parse("bad/name").is_err());
        assert!(SkillId::parse("bad\\name").is_err());
        assert!(SkillId::parse("good-name").is_ok());
    }

    #[test]
    fn frontmatter_is_split_from_body() {
        let (frontmatter, body) =
            split_frontmatter("---\nname: x\n---\n# Body\n").expect("valid frontmatter");
        assert_eq!(frontmatter, "name: x\n");
        assert_eq!(body, "# Body\n");
    }

    #[test]
    fn frontmatter_requires_closing_delimiter() {
        assert!(split_frontmatter("---\nname: x\n").is_none());
    }
}
