use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use dutch_config::{DUTCH_PROJECT_DIR, ProjectTrustState};

use crate::SkillsError;
use crate::skill::{SKILL_MD_FILE, Skill, SkillDescriptor, SkillId, SkillSource, parse_skill_file};

/// Loads global and project-local skills with progressive disclosure.
#[derive(Debug, Clone)]
pub struct SkillLoader {
    global_dir: PathBuf,
    project_root: Option<PathBuf>,
    trust: ProjectTrustState,
}

impl SkillLoader {
    /// Creates a skill loader.
    #[must_use]
    pub fn new(
        global_dir: impl Into<PathBuf>,
        project_root: Option<PathBuf>,
        trust: ProjectTrustState,
    ) -> Self {
        Self {
            global_dir: global_dir.into(),
            project_root,
            trust,
        }
    }

    /// Returns the compact skill index.
    ///
    /// Local project skills are included only when the project is trusted. A
    /// local skill with the same id as a global skill replaces it.
    ///
    /// # Errors
    ///
    /// Returns [`SkillsError::Io`] when a directory or file cannot be read and
    /// [`SkillsError::InvalidSkill`] when a `SKILL.md` is malformed or missing.
    pub fn list_descriptors(&self) -> Result<Vec<SkillDescriptor>, SkillsError> {
        let mut skills = BTreeMap::new();

        for descriptor in Self::scan_dir(&self.global_dir.join("skills"), SkillSource::Global)? {
            skills.insert(descriptor.id.clone(), descriptor);
        }

        if self.trust.is_trusted()
            && let Some(project_root) = &self.project_root
        {
            let local_dir = project_root.join(DUTCH_PROJECT_DIR).join("skills");
            for descriptor in Self::scan_dir(&local_dir, SkillSource::Local)? {
                skills.insert(descriptor.id.clone(), descriptor);
            }
        }

        Ok(skills.into_values().collect())
    }

    /// Loads the full body of a known skill.
    ///
    /// # Errors
    ///
    /// Returns [`SkillsError::SkillNotFound`] for an unknown id and the same
    /// errors as [`SkillLoader::list_descriptors`].
    pub fn load_full_body(&self, id: &SkillId) -> Result<Skill, SkillsError> {
        let descriptor = self
            .list_descriptors()?
            .into_iter()
            .find(|descriptor| &descriptor.id == id)
            .ok_or_else(|| SkillsError::SkillNotFound(id.clone()))?;

        let content = fs::read_to_string(&descriptor.path).map_err(|source| SkillsError::Io {
            path: descriptor.path.clone(),
            source,
        })?;
        parse_skill_file(&descriptor.path, &content, descriptor.source)
    }

    fn scan_dir(dir: &Path, source: SkillSource) -> Result<Vec<SkillDescriptor>, SkillsError> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(SkillsError::Io {
                    path: dir.to_path_buf(),
                    source,
                });
            }
        };

        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| SkillsError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            if path.is_dir() {
                paths.push(path);
            }
        }
        paths.sort();

        let mut descriptors = Vec::new();
        for path in paths {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'))
            {
                continue;
            }

            let skill_path = path.join(SKILL_MD_FILE);
            if !skill_path.is_file() {
                return Err(SkillsError::InvalidSkill {
                    path,
                    message: "missing SKILL.md".to_string(),
                });
            }

            let content = fs::read_to_string(&skill_path).map_err(|source| SkillsError::Io {
                path: skill_path.clone(),
                source,
            })?;
            let skill = parse_skill_file(&skill_path, &content, source)?;
            descriptors.push(skill.descriptor);
        }

        Ok(descriptors)
    }
}
