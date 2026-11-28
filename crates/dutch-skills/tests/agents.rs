#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use dutch_skills::{AgentsMdLayerKind, AgentsMdLoader, SkillsError};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    global_dir: PathBuf,
    repo_root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let global_dir = temp.path().join("global");
        let repo_root = temp.path().join("repo");
        fs::create_dir_all(&global_dir).expect("create global dir");
        fs::create_dir_all(repo_root.join("sub1").join("sub2")).expect("create repo dirs");
        Self {
            _temp: temp,
            global_dir,
            repo_root,
        }
    }

    #[allow(clippy::unused_self)]
    fn write(&self, path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, content).expect("write file");
    }
}

#[test]
fn three_level_hierarchy_is_assembled_in_order() {
    let fixture = Fixture::new();
    fixture.write(&fixture.global_dir.join("AGENTS.md"), "GLOBAL");
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "REPO");
    fixture.write(&fixture.repo_root.join("sub1/AGENTS.md"), "SUB1");
    fixture.write(&fixture.repo_root.join("sub1/sub2/AGENTS.md"), "SUB2");

    let cwd = fixture.repo_root.join("sub1/sub2");
    let document = AgentsMdLoader::new(&fixture.global_dir)
        .load(Some(&fixture.repo_root), &cwd)
        .expect("load hierarchy");

    assert_eq!(document.content, "GLOBAL\n\nREPO\n\nSUB1\n\nSUB2");
    assert_eq!(document.layers.len(), 4);
    assert_eq!(document.layers[0].kind, AgentsMdLayerKind::Global);
    assert_eq!(document.layers[1].kind, AgentsMdLayerKind::Repo);
    assert_eq!(document.layers[2].kind, AgentsMdLayerKind::Directory);
    assert_eq!(document.layers[3].kind, AgentsMdLayerKind::Directory);
    assert!(!document.truncated);
    assert!(document.warning.is_none());
}

#[test]
fn global_override_takes_precedence() {
    let fixture = Fixture::new();
    fixture.write(&fixture.global_dir.join("AGENTS.md"), "BASE");
    fixture.write(&fixture.global_dir.join("AGENTS.override.md"), "OVERRIDE");
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "REPO");

    let document = AgentsMdLoader::new(&fixture.global_dir)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert_eq!(document.content, "OVERRIDE\n\nREPO");
    assert_eq!(document.layers.len(), 2);
    assert!(
        document.layers[0]
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "AGENTS.override.md")
    );
}

#[test]
fn directory_override_takes_precedence() {
    let fixture = Fixture::new();
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "REPO");
    fixture.write(&fixture.repo_root.join("sub1/AGENTS.md"), "BASE");
    fixture.write(
        &fixture.repo_root.join("sub1/AGENTS.override.md"),
        "OVERRIDE",
    );

    let cwd = fixture.repo_root.join("sub1");
    let document = AgentsMdLoader::new(&fixture.global_dir)
        .load(Some(&fixture.repo_root), &cwd)
        .expect("load hierarchy");

    assert_eq!(document.content, "REPO\n\nOVERRIDE");
    assert!(!document.content.contains("BASE"));
}

#[test]
fn budget_skips_later_layers_deterministically() {
    let fixture = Fixture::new();
    fixture.write(&fixture.global_dir.join("AGENTS.md"), "GLOBAL");
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "REPO");

    let document = AgentsMdLoader::with_max_bytes(&fixture.global_dir, 8)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert_eq!(document.content, "GLOBAL");
    assert_eq!(document.layers.len(), 1);
    assert!(document.truncated);
    assert_eq!(document.total_bytes, 10);
    assert_eq!(document.included_bytes, 6);
    let warning = document.warning.expect("warning");
    assert!(warning.contains("AGENTS.md budget exceeded"));
    assert!(warning.contains("skipped"));
}

#[test]
fn budget_truncates_current_layer_at_utf8_boundary() {
    let fixture = Fixture::new();
    fixture.write(&fixture.global_dir.join("AGENTS.md"), "αβγ");
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "REPO");

    let document = AgentsMdLoader::with_max_bytes(&fixture.global_dir, 4)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert_eq!(document.content, "αβ");
    assert_eq!(document.included_bytes, 4);
    assert_eq!(document.layers.len(), 1);
    assert!(document.layers[0].truncated);
    assert!(document.truncated);
    assert!(document.warning.expect("warning").contains("truncated"));
}

#[test]
fn cwd_outside_repo_is_rejected() {
    let fixture = Fixture::new();
    let outside = fixture
        .repo_root
        .parent()
        .expect("temp parent")
        .join("outside");
    fs::create_dir_all(&outside).expect("create outside dir");

    let error = AgentsMdLoader::new(&fixture.global_dir)
        .load(Some(&fixture.repo_root), &outside)
        .expect_err("cwd outside repo must fail");
    assert!(matches!(error, SkillsError::CwdOutsideRepo { .. }));
}

#[test]
fn missing_files_produce_empty_document() {
    let fixture = Fixture::new();
    let document = AgentsMdLoader::new(&fixture.global_dir)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert!(document.content.is_empty());
    assert!(document.layers.is_empty());
    assert!(!document.truncated);
    assert!(document.warning.is_none());
}

#[test]
fn same_file_is_not_loaded_twice() {
    let fixture = Fixture::new();
    fixture.write(&fixture.repo_root.join("AGENTS.md"), "ONE");

    let document = AgentsMdLoader::new(&fixture.repo_root)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert_eq!(document.content, "ONE");
    assert_eq!(document.layers.len(), 1);
}

#[test]
fn zero_budget_disables_all_layers() {
    let fixture = Fixture::new();
    fixture.write(&fixture.global_dir.join("AGENTS.md"), "GLOBAL");

    let document = AgentsMdLoader::with_max_bytes(&fixture.global_dir, 0)
        .load(Some(&fixture.repo_root), &fixture.repo_root)
        .expect("load hierarchy");

    assert!(document.content.is_empty());
    assert!(document.layers.is_empty());
    assert!(document.truncated);
    assert!(document.warning.is_some());
}
