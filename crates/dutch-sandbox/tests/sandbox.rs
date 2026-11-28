#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;

use dutch_sandbox::{MacOsSeatbeltSandbox, SandboxBackend, SandboxError, SandboxProfile};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    workspace: std::path::PathBuf,
    home: std::path::PathBuf,
    sandbox: MacOsSeatbeltSandbox,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let workspace = temp.path().join("workspace");
        let home = temp.path().join("home");
        fs::create_dir_all(workspace.join("src")).expect("create workspace");
        fs::create_dir_all(home.join(".ssh")).expect("create home");
        let sandbox = MacOsSeatbeltSandbox::with_home_dir(&home);
        Self {
            _temp: temp,
            workspace,
            home,
            sandbox,
        }
    }
}

#[test]
fn read_only_profile_denies_writes_and_network() {
    let fixture = Fixture::new();
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::ReadOnly,
            &fixture.workspace,
            "/bin/echo",
            &["hi".to_string()],
        )
        .expect("wrap read-only command");

    assert_eq!(command.program, "/usr/bin/sandbox-exec");
    let profile = &command.args[1];
    assert!(profile.contains("(deny default)"));
    assert!(profile.contains("(deny network*)"));
    assert!(!profile.contains("(allow file-write* (subpath"));
}

#[test]
fn workspace_write_profile_allows_workspace_and_protects_sensitive_paths() {
    let fixture = Fixture::new();
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            "/bin/echo",
            &["hi".to_string()],
        )
        .expect("wrap workspace-write command");

    let profile = &command.args[1];
    assert!(profile.contains("(allow file-write* (subpath"));
    assert!(profile.contains(".git/hooks"));
    assert!(profile.contains(".ssh"));
    assert!(profile.contains(".config/dutch"));
    assert!(profile.contains("(deny network*)"));
}

#[test]
fn write_inside_workspace_is_allowed() {
    let fixture = Fixture::new();
    fixture
        .sandbox
        .check_write_path(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            &fixture.workspace.join("src/main.rs"),
        )
        .expect("workspace write is allowed");
}

#[test]
fn write_outside_workspace_is_rejected() {
    let fixture = Fixture::new();
    let outside = fixture
        .workspace
        .parent()
        .expect("parent")
        .join("outside.txt");
    let error = fixture
        .sandbox
        .check_write_path(SandboxProfile::WorkspaceWrite, &fixture.workspace, &outside)
        .expect_err("outside write must fail");
    assert!(matches!(error, SandboxError::PathOutsideWorkspace { .. }));
}

#[test]
fn git_hooks_are_protected() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.workspace.join(".git/hooks")).expect("create hooks dir");
    let error = fixture
        .sandbox
        .check_write_path(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            &fixture.workspace.join(".git/hooks/pre-commit"),
        )
        .expect_err("git hooks must be protected");
    assert!(matches!(error, SandboxError::ProtectedPath { .. }));
}

#[test]
fn ssh_is_protected() {
    let fixture = Fixture::new();
    let error = fixture
        .sandbox
        .check_write_path(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            &fixture.home.join(".ssh/id_rsa"),
        )
        .expect_err("ssh must be protected");
    assert!(matches!(error, SandboxError::ProtectedPath { .. }));
}

#[test]
fn read_only_profile_rejects_writes() {
    let fixture = Fixture::new();
    let error = fixture
        .sandbox
        .check_write_path(
            SandboxProfile::ReadOnly,
            &fixture.workspace,
            &fixture.workspace.join("src/main.rs"),
        )
        .expect_err("read-only write must fail");
    assert!(matches!(error, SandboxError::ReadOnly { .. }));
}

#[test]
fn unrestricted_profile_allows_any_write() {
    let fixture = Fixture::new();
    fixture
        .sandbox
        .check_write_path(
            SandboxProfile::Unrestricted,
            &fixture.workspace,
            &fixture
                .workspace
                .parent()
                .expect("parent")
                .join("outside.txt"),
        )
        .expect("unrestricted write is allowed");
}

#[test]
fn unrestricted_profile_does_not_wrap_command() {
    let fixture = Fixture::new();
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::Unrestricted,
            &fixture.workspace,
            "/bin/echo",
            &["hi".to_string()],
        )
        .expect("wrap unrestricted");
    assert_eq!(command.program, "/bin/echo");
    assert_eq!(command.args, vec!["hi".to_string()]);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_allows_workspace_and_denies_outside() {
    let fixture = Fixture::new();
    let inside = fixture.workspace.join("inside.txt");
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            "/bin/sh",
            &[
                "-c".to_string(),
                format!("echo inside > '{}'", inside.display()),
            ],
        )
        .expect("wrap inside command");

    let status = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .status()
        .await
        .expect("run inside command");
    assert!(status.success());
    assert!(inside.exists());

    let outside = fixture
        .workspace
        .parent()
        .expect("parent")
        .join("outside.txt");
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            "/bin/sh",
            &[
                "-c".to_string(),
                format!("echo outside > '{}'", outside.display()),
            ],
        )
        .expect("wrap outside command");

    let status = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .status()
        .await
        .expect("run outside command");
    assert!(!status.success());
    assert!(!outside.exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_denies_ssh_writes() {
    let fixture = Fixture::new();
    let ssh_file = fixture.home.join(".ssh/dutch-test");
    let command = fixture
        .sandbox
        .wrap_command(
            SandboxProfile::WorkspaceWrite,
            &fixture.workspace,
            "/bin/sh",
            &[
                "-c".to_string(),
                format!("echo secret > '{}'", ssh_file.display()),
            ],
        )
        .expect("wrap ssh command");

    let status = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .status()
        .await
        .expect("run ssh command");
    assert!(!status.success());
    assert!(!ssh_file.exists());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn unsupported_platform_is_reported() {
    let error = MacOsSeatbeltSandbox::new().expect_err("non-macOS must be unsupported");
    assert!(matches!(error, SandboxError::UnsupportedPlatform { .. }));
}
