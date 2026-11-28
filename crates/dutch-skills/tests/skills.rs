#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use dutch_skills::{ProjectTrustState, SkillId, SkillLoader, SkillSource, SkillsError};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    global_dir: PathBuf,
    project_root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let global_dir = temp.path().join("global");
        let project_root = temp.path().join("project");
        fs::create_dir_all(&global_dir).expect("create global dir");
        fs::create_dir_all(project_root.join(".dutch")).expect("create project dir");
        Self {
            _temp: temp,
            global_dir,
            project_root,
        }
    }

    #[allow(clippy::unused_self)]
    fn write_skill(&self, base: &Path, name: &str, frontmatter: &str, body: &str) {
        let dir = base.join("skills").join(name);
        fs::create_dir_all(&dir).expect("create skill dir");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\n{frontmatter}\n---\n{body}\n"),
        )
        .expect("write skill");
    }

    fn loader(&self, trust: ProjectTrustState) -> SkillLoader {
        SkillLoader::new(&self.global_dir, Some(self.project_root.clone()), trust)
    }
}

#[test]
fn parses_frontmatter_and_body() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "alpha",
        "name: alpha\ndescription: Alpha skill\ntriggers:\n  - cargo\n  - rust",
        "# Steps\nDo it.",
    );

    let loader = fixture.loader(ProjectTrustState::Untrusted);
    let descriptors = loader.list_descriptors().expect("list descriptors");
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id.as_str(), "alpha");
    assert_eq!(descriptors[0].description, "Alpha skill");
    assert_eq!(descriptors[0].triggers, vec!["cargo", "rust"]);
    assert_eq!(descriptors[0].source, SkillSource::Global);
    assert!(
        descriptors[0]
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "SKILL.md")
    );

    let skill = loader
        .load_full_body(&SkillId::parse("alpha").expect("valid id"))
        .expect("load body");
    assert_eq!(skill.body, "# Steps\nDo it.");
}

#[test]
fn local_skills_require_trust() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "global-skill",
        "name: global-skill\ndescription: Global",
        "GLOBAL BODY",
    );
    fixture.write_skill(
        &fixture.project_root.join(".dutch"),
        "local-skill",
        "name: local-skill\ndescription: Local",
        "LOCAL BODY",
    );

    let untrusted = fixture.loader(ProjectTrustState::Untrusted);
    let descriptors = untrusted.list_descriptors().expect("list descriptors");
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id.as_str(), "global-skill");
    let error = untrusted
        .load_full_body(&SkillId::parse("local-skill").expect("valid id"))
        .expect_err("local skill must not be visible");
    assert!(matches!(error, SkillsError::SkillNotFound(_)));

    let trusted = fixture.loader(ProjectTrustState::Trusted);
    let descriptors = trusted.list_descriptors().expect("list descriptors");
    assert_eq!(descriptors.len(), 2);
    assert_eq!(descriptors[0].id.as_str(), "global-skill");
    assert_eq!(descriptors[1].id.as_str(), "local-skill");
    let skill = trusted
        .load_full_body(&SkillId::parse("local-skill").expect("valid id"))
        .expect("trusted local skill");
    assert_eq!(skill.body, "LOCAL BODY");
}

#[test]
fn local_skill_overrides_global_with_same_id() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "shared",
        "name: shared\ndescription: Global",
        "GLOBAL",
    );
    fixture.write_skill(
        &fixture.project_root.join(".dutch"),
        "shared",
        "name: shared\ndescription: Local",
        "LOCAL",
    );

    let descriptors = fixture
        .loader(ProjectTrustState::Trusted)
        .list_descriptors()
        .expect("list descriptors");
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].source, SkillSource::Local);
    assert_eq!(descriptors[0].description, "Local");
}

#[test]
fn missing_frontmatter_is_rejected() {
    let fixture = Fixture::new();
    let dir = fixture.global_dir.join("skills/broken");
    fs::create_dir_all(&dir).expect("create skill dir");
    fs::write(dir.join("SKILL.md"), "# No frontmatter\n").expect("write skill");

    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect_err("missing frontmatter must fail");
    assert!(matches!(error, SkillsError::InvalidSkill { .. }));
    assert!(error.to_string().contains("frontmatter"));
}

#[test]
fn missing_name_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "no-name",
        "description: Missing name",
        "BODY",
    );

    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect_err("missing name must fail");
    assert!(error.to_string().contains("name"));
}

#[test]
fn missing_description_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_skill(&fixture.global_dir, "no-desc", "name: no-desc", "BODY");

    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect_err("missing description must fail");
    assert!(error.to_string().contains("description"));
}

#[test]
fn triggers_accept_string_and_array() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "string-trigger",
        "name: string-trigger\ndescription: String\ntriggers: \"cargo\"",
        "BODY",
    );
    fixture.write_skill(
        &fixture.global_dir,
        "array-trigger",
        "name: array-trigger\ndescription: Array\ntriggers:\n  - rust\n  - workspace",
        "BODY",
    );

    let descriptors = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect("list descriptors");
    let string_trigger = descriptors
        .iter()
        .find(|descriptor| descriptor.id.as_str() == "string-trigger")
        .expect("string-trigger");
    let array_trigger = descriptors
        .iter()
        .find(|descriptor| descriptor.id.as_str() == "array-trigger")
        .expect("array-trigger");
    assert_eq!(string_trigger.triggers, vec!["cargo"]);
    assert_eq!(array_trigger.triggers, vec!["rust", "workspace"]);
}

#[test]
fn invalid_skill_id_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.global_dir,
        "bad",
        "name: \"bad/name\"\ndescription: Bad",
        "BODY",
    );

    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect_err("invalid id must fail");
    assert!(matches!(error, SkillsError::InvalidSkillId(_)));
}

#[test]
fn load_full_body_unknown_id_is_rejected() {
    let fixture = Fixture::new();
    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .load_full_body(&SkillId::parse("missing").expect("valid id"))
        .expect_err("unknown id must fail");
    assert!(matches!(error, SkillsError::SkillNotFound(_)));
}

#[test]
fn skill_directory_without_skill_md_is_rejected() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.global_dir.join("skills/broken")).expect("create skill dir");

    let error = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect_err("missing SKILL.md must fail");
    assert!(matches!(error, SkillsError::InvalidSkill { .. }));
    assert!(error.to_string().contains("SKILL.md"));
}

#[test]
fn hidden_directories_are_ignored() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.global_dir.join("skills/.hidden")).expect("create hidden dir");

    let descriptors = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect("hidden dirs are ignored");
    assert!(descriptors.is_empty());
}

#[test]
fn untrusted_local_skill_is_not_loaded_even_if_malformed() {
    let fixture = Fixture::new();
    let local_dir = fixture.project_root.join(".dutch/skills/broken");
    fs::create_dir_all(&local_dir).expect("create local skill dir");
    fs::write(local_dir.join("SKILL.md"), "not frontmatter\n").expect("write skill");

    let descriptors = fixture
        .loader(ProjectTrustState::Untrusted)
        .list_descriptors()
        .expect("untrusted local skill is not parsed");
    assert!(descriptors.is_empty());
}

#[test]
fn local_skills_are_not_loaded_without_project_root() {
    let fixture = Fixture::new();
    fixture.write_skill(
        &fixture.project_root.join(".dutch"),
        "local-skill",
        "name: local-skill\ndescription: Local",
        "LOCAL",
    );

    let loader = SkillLoader::new(&fixture.global_dir, None, ProjectTrustState::Trusted);
    let descriptors = loader.list_descriptors().expect("list descriptors");
    assert!(descriptors.is_empty());
}
