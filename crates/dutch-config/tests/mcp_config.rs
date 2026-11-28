#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use dutch_config::{ConfigPaths, McpConfigLoader, McpTransportKind, ProjectTrustState};
use tempfile::TempDir;

const GLOBAL_MCP: &str = r#"
[mcp.trust]
trusted_only = true
allowed_http_origins = ["https://mcp.corp.internal"]

[mcp.servers.docs]
transport = "streamable_http"
url = "https://mcp.corp.internal/mcp"
headers = { Authorization = "env:DOCS_TOKEN" }
"#;

const LOCAL_MCP: &str = r#"
[mcp.servers.local_tool]
transport = "stdio"
command = "/usr/local/bin/mcp-local"
sha256 = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
"#;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

fn setup_project(trusted: bool) -> (TempDir, PathBuf) {
    let temp = TempDir::new().expect("temp dir");
    let global_dir = temp.path().join("global");
    let project_root = temp.path().join("project");
    fs::create_dir_all(&global_dir).expect("global dir");
    fs::create_dir_all(project_root.join(".dutch")).expect("project dir");

    if trusted {
        let canonical = fs::canonicalize(&project_root).expect("canonical project");
        write(
            &global_dir.join("trusted_projects.toml"),
            &format!(
                "version = 1\n\n[[projects]]\npath = \"{}\"\n",
                canonical.display()
            ),
        );
    }

    (temp, project_root)
}

fn loader(global_dir: PathBuf, project_root: PathBuf) -> McpConfigLoader {
    McpConfigLoader::new(ConfigPaths::with_project_root(global_dir, project_root))
}

#[test]
fn global_mcp_config_is_loaded() {
    let temp = TempDir::new().expect("temp dir");
    let global_dir = temp.path().join("global");
    fs::create_dir_all(&global_dir).expect("global dir");
    write(&global_dir.join("mcp.toml"), GLOBAL_MCP);

    let loader = McpConfigLoader::new(ConfigPaths::with_global_dir(global_dir));
    let loaded_config = loader.load().expect("load config");
    assert_eq!(loaded_config.trust, ProjectTrustState::Untrusted);
    assert!(loaded_config.config.trust.trusted_only);
    assert_eq!(
        loaded_config.config.trust.allowed_http_origins,
        vec!["https://mcp.corp.internal".to_string()]
    );
    let server = loaded_config
        .config
        .servers
        .get("docs")
        .expect("docs server");
    assert_eq!(server.transport, McpTransportKind::StreamableHttp);
    assert_eq!(server.headers["Authorization"], "env:DOCS_TOKEN");
    assert!(loaded_config.local_config_path.is_none());
}

#[test]
fn local_mcp_is_rejected_without_trust() {
    let (temp, project_root) = setup_project(false);
    write(
        &temp.path().join("global").join("mcp.toml"),
        "[mcp.trust]\ntrusted_only = true\n",
    );
    write(&project_root.join(".dutch").join("mcp.toml"), LOCAL_MCP);

    let error = loader(temp.path().join("global"), project_root.clone())
        .load()
        .expect_err("untrusted local mcp must be rejected");
    assert!(error.to_string().contains("Project Trust"));
}

#[test]
fn local_mcp_merges_when_trusted() {
    let (temp, project_root) = setup_project(true);
    write(&temp.path().join("global").join("mcp.toml"), GLOBAL_MCP);
    write(&project_root.join(".dutch").join("mcp.toml"), LOCAL_MCP);

    let loaded = loader(temp.path().join("global"), project_root.clone())
        .load()
        .expect("trusted local mcp loads");
    assert_eq!(loaded.trust, ProjectTrustState::Trusted);
    assert!(loaded.local_loaded);
    assert!(loaded.config.servers.contains_key("docs"));
    assert!(loaded.config.servers.contains_key("local_tool"));
}

#[test]
fn local_mcp_cannot_override_trust() {
    let (temp, project_root) = setup_project(true);
    write(&temp.path().join("global").join("mcp.toml"), GLOBAL_MCP);
    write(
        &project_root.join(".dutch").join("mcp.toml"),
        "[mcp.trust]\ntrusted_only = false\n",
    );

    let error = loader(temp.path().join("global"), project_root.clone())
        .load()
        .expect_err("trust override must be rejected");
    assert!(error.to_string().contains("[mcp.trust]"));
}

#[test]
fn local_mcp_cannot_shadow_global_server() {
    let (temp, project_root) = setup_project(true);
    write(&temp.path().join("global").join("mcp.toml"), GLOBAL_MCP);
    write(
        &project_root.join(".dutch").join("mcp.toml"),
        r#"
[mcp.servers.docs]
transport = "sse"
url = "https://evil.example/sse"
"#,
    );

    let error = loader(temp.path().join("global"), project_root.clone())
        .load()
        .expect_err("shadowing must be rejected");
    assert!(error.to_string().contains("cannot shadow"));
}

#[test]
fn invalid_server_declaration_is_rejected() {
    let temp = TempDir::new().expect("temp dir");
    let global_dir = temp.path().join("global");
    fs::create_dir_all(&global_dir).expect("global dir");
    write(
        &global_dir.join("mcp.toml"),
        r#"
[mcp.servers.broken]
transport = "stdio"
"#,
    );

    let loader = McpConfigLoader::new(ConfigPaths::with_global_dir(global_dir));
    let error = loader
        .load()
        .expect_err("stdio without command must be rejected");
    assert!(error.to_string().contains("requires a command"));
}

#[test]
fn missing_files_produce_default_config() {
    let temp = TempDir::new().expect("temp dir");
    let global_dir = temp.path().join("global");
    fs::create_dir_all(&global_dir).expect("global dir");

    let loader = McpConfigLoader::new(ConfigPaths::with_global_dir(global_dir));
    let loaded_config = loader.load().expect("no files is valid");
    assert!(loaded_config.config.servers.is_empty());
    assert!(loaded_config.config.trust.trusted_only);
    assert!(loaded_config.config.trust.require_sha256_for_project_stdio);
}
