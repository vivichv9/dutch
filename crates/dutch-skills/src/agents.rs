use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use dutch_config::DEFAULT_AGENTS_MD_MAX_BYTES;

use crate::SkillsError;

/// Canonical project instructions file name.
pub const AGENTS_MD_FILE: &str = "AGENTS.md";

/// Per-directory override file name.
pub const AGENTS_OVERRIDE_MD_FILE: &str = "AGENTS.override.md";

/// Source of one `AGENTS.md` layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentsMdLayerKind {
    /// `~/.config/dutch/AGENTS.md`.
    Global,
    /// `<repo_root>/AGENTS.md`.
    Repo,
    /// An intermediate directory between the repo root and `cwd`.
    Directory,
}

/// Metadata about one loaded instructions layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentsMdLayer {
    /// Path of the file.
    pub path: PathBuf,
    /// Hierarchy level.
    pub kind: AgentsMdLayerKind,
    /// Raw file size in bytes.
    pub bytes: usize,
    /// Whether the layer was partially included due to the byte budget.
    pub truncated: bool,
}

/// Concatenated project instructions with deterministic budget handling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentsMdDocument {
    /// Concatenated content, with layers separated by a blank line.
    pub content: String,
    /// Layers included in the content, in precedence order.
    pub layers: Vec<AgentsMdLayer>,
    /// Whether any layer was truncated or skipped.
    pub truncated: bool,
    /// Deterministic warning shown by the TUI and `/agents-md`.
    pub warning: Option<String>,
    /// Total raw bytes of all discovered layers.
    pub total_bytes: usize,
    /// Bytes included in `content`.
    pub included_bytes: usize,
}

struct RawLayer {
    layer: AgentsMdLayer,
    content: String,
}

/// Loads the hierarchical `AGENTS.md` stack.
#[derive(Debug, Clone)]
pub struct AgentsMdLoader {
    global_dir: PathBuf,
    max_bytes: usize,
}

impl AgentsMdLoader {
    /// Creates a loader with the default 32 KiB budget.
    #[must_use]
    pub fn new(global_dir: impl Into<PathBuf>) -> Self {
        Self::with_max_bytes(global_dir, DEFAULT_AGENTS_MD_MAX_BYTES)
    }

    /// Creates a loader with an explicit byte budget.
    #[must_use]
    pub fn with_max_bytes(global_dir: impl Into<PathBuf>, max_bytes: usize) -> Self {
        Self {
            global_dir: global_dir.into(),
            max_bytes,
        }
    }

    /// Configured byte budget.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Loads global, repository and directory instructions in precedence order.
    ///
    /// # Errors
    ///
    /// Returns [`SkillsError::Io`] when a file cannot be read or canonicalized,
    /// and [`SkillsError::CwdOutsideRepo`] when `cwd` is not inside `repo_root`.
    pub fn load(
        &self,
        repo_root: Option<&Path>,
        cwd: &Path,
    ) -> Result<AgentsMdDocument, SkillsError> {
        let mut layers = Vec::new();
        let mut seen = HashSet::new();

        if let Some(path) = pick_agents_file(&self.global_dir) {
            push_layer(&mut layers, &mut seen, &path, AgentsMdLayerKind::Global)?;
        }

        if let Some(repo_root) = repo_root {
            let repo_root = canonicalize(repo_root)?;
            let cwd = canonicalize(cwd)?;
            if !cwd.starts_with(&repo_root) {
                return Err(SkillsError::CwdOutsideRepo { cwd });
            }

            if let Some(path) = pick_agents_file(&repo_root) {
                push_layer(&mut layers, &mut seen, &path, AgentsMdLayerKind::Repo)?;
            }

            let mut directories = Vec::new();
            for ancestor in cwd.ancestors() {
                if ancestor == repo_root {
                    break;
                }
                directories.push(ancestor.to_path_buf());
            }
            directories.reverse();

            for directory in directories {
                if let Some(path) = pick_agents_file(&directory) {
                    push_layer(&mut layers, &mut seen, &path, AgentsMdLayerKind::Directory)?;
                }
            }
        }

        Ok(assemble(&layers, self.max_bytes))
    }
}

fn pick_agents_file(directory: &Path) -> Option<PathBuf> {
    let override_path = directory.join(AGENTS_OVERRIDE_MD_FILE);
    if override_path.is_file() {
        return Some(override_path);
    }

    let path = directory.join(AGENTS_MD_FILE);
    path.is_file().then_some(path)
}

fn push_layer(
    layers: &mut Vec<RawLayer>,
    seen: &mut HashSet<PathBuf>,
    path: &Path,
    kind: AgentsMdLayerKind,
) -> Result<(), SkillsError> {
    let canonical = canonicalize(path)?;
    if !seen.insert(canonical) {
        return Ok(());
    }

    let content = fs::read_to_string(path).map_err(|source| SkillsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    layers.push(RawLayer {
        layer: AgentsMdLayer {
            path: path.to_path_buf(),
            kind,
            bytes: content.len(),
            truncated: false,
        },
        content,
    });
    Ok(())
}

fn assemble(layers: &[RawLayer], max_bytes: usize) -> AgentsMdDocument {
    let total_bytes: usize = layers.iter().map(|raw| raw.layer.bytes).sum();
    let mut content = String::new();
    let mut included = Vec::new();
    let mut skipped = Vec::new();
    let mut truncated = false;

    for (index, raw) in layers.iter().enumerate() {
        let separator = if content.is_empty() { 0 } else { 2 };
        let Some(remaining) = max_bytes.checked_sub(content.len() + separator) else {
            skipped.extend(layers[index..].iter().map(|item| item.layer.clone()));
            truncated = true;
            break;
        };

        if raw.layer.bytes <= remaining {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(&raw.content);
            included.push(raw.layer.clone());
            continue;
        }

        if remaining > 0 {
            let prefix = truncate_utf8(&raw.content, remaining);
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(prefix);
            let mut layer = raw.layer.clone();
            layer.truncated = true;
            included.push(layer);
            skipped.extend(layers[index + 1..].iter().map(|item| item.layer.clone()));
        } else {
            skipped.extend(layers[index..].iter().map(|item| item.layer.clone()));
        }
        truncated = true;
        break;
    }

    let warning = if truncated || !skipped.is_empty() {
        let mut affected: Vec<String> = included
            .iter()
            .filter(|layer| layer.truncated)
            .map(|layer| {
                format!(
                    "{} ({} bytes, truncated)",
                    layer.path.display(),
                    layer.bytes
                )
            })
            .collect();
        affected.extend(
            skipped
                .iter()
                .map(|layer| format!("{} ({} bytes, skipped)", layer.path.display(), layer.bytes)),
        );
        Some(format!(
            "AGENTS.md budget exceeded: max {max_bytes} bytes; affected layers: {}",
            affected.join(", ")
        ))
    } else {
        None
    };

    AgentsMdDocument {
        included_bytes: content.len(),
        content,
        layers: included,
        truncated,
        warning,
        total_bytes,
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn canonicalize(path: &Path) -> Result<PathBuf, SkillsError> {
    fs::canonicalize(path).map_err(|source| SkillsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate_utf8("αβ", 1), "");
        assert_eq!(truncate_utf8("αβ", 2), "α");
        assert_eq!(truncate_utf8("abc", 10), "abc");
    }
}
