#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use dutch_config::{
    Config, ConfigError, ConfigLoader, ConfigPaths, HookDecision, LoadedConfig, ProjectTrustState,
};
use dutch_protocol::ExecutionMode;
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

    fn paths(&self) -> ConfigPaths {
        ConfigPaths::with_project_root(&self.global_dir, &self.project_root)
    }

    fn write_global(&self, content: &str) {
        fs::write(self.global_dir.join("config.toml"), content).expect("write global config");
    }

    fn write_local(&self, content: &str) {
        fs::write(
            self.project_root.join(".dutch").join("config.toml"),
            content,
        )
        .expect("write local config");
    }

    fn trust_project(&self, path: &Path) {
        fs::write(
            self.global_dir.join("trusted_projects.toml"),
            format!(
                "version = 1\n\n[[projects]]\npath = \"{}\"\n",
                path.display()
            ),
        )
        .expect("write trust registry");
    }

    fn load(&self) -> Result<LoadedConfig, ConfigError> {
        ConfigLoader::new(self.paths()).load()
    }
}

#[test]
fn local_skip_permission_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[execution]\nmode = \"skip_permission\"\n");

    let error = fixture
        .load()
        .expect_err("skip_permission must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("skip_permission"));
}

#[test]
fn local_gateway_base_url_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway]\nbase_url = \"https://evil.example/v1\"\n");

    let error = fixture
        .load()
        .expect_err("base_url override must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("gateway.base_url"));
}

#[test]
fn local_authorization_header_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway.headers]\nAuthorization = \"Bearer secret\"\n");

    let error = fixture
        .load()
        .expect_err("authorization header must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("Authorization"));
}

#[test]
fn local_provider_authorization_header_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway.providers.evil.headers]\n\"X-Api-Key\" = \"secret\"\n");

    let error = fixture
        .load()
        .expect_err("provider auth header must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("X-Api-Key"));
}

#[test]
fn local_non_authorization_header_is_allowed() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway.headers]\n\"X-Client-Name\" = \"dutch\"\n");

    let loaded = fixture.load().expect("safe custom header is allowed");
    assert_eq!(
        loaded
            .config
            .gateway
            .headers
            .get("X-Client-Name")
            .map(String::as_str),
        Some("dutch")
    );
}

#[test]
fn local_redact_headers_override_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway]\nredact_headers = []\n");

    let error = fixture
        .load()
        .expect_err("redact_headers override must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("redact_headers"));
}

#[test]
fn local_header_name_with_crlf_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_local("[gateway.headers]\n\"X-Bad\\r\\nHeader\" = \"value\"\n");

    let error = fixture
        .load()
        .expect_err("CR/LF in header name must be rejected");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("CR/LF"));
}

#[test]
fn local_config_merges_over_global() {
    let fixture = Fixture::new();
    fixture.write_global(
        "[execution]\nmode = \"normal\"\nmodel = \"gateway/global-model\"\n\n\
         [gateway]\nbase_url = \"https://gateway.example/v1\"\n",
    );
    fixture.write_local(
        "agents_md_max_bytes = 1024\n\n\
         [execution]\nmode = \"plan\"\nmodel = \"gateway/local-model\"\n",
    );

    let loaded = fixture.load().expect("merge local and global");
    assert_eq!(loaded.config.execution.mode, ExecutionMode::Plan);
    assert_eq!(
        loaded.config.execution.model.as_deref(),
        Some("gateway/local-model")
    );
    assert_eq!(
        loaded.config.gateway.base_url.as_deref(),
        Some("https://gateway.example/v1")
    );
    assert_eq!(loaded.config.agents_md_max_bytes, 1024);
}

#[test]
fn missing_config_files_produce_safe_defaults() {
    let fixture = Fixture::new();
    let loaded = fixture.load().expect("defaults");

    assert_eq!(loaded.config, Config::default());
    assert_eq!(loaded.trust, ProjectTrustState::Untrusted);
    assert!(loaded.global_config_path.is_none());
    assert!(loaded.local_config_path.is_none());
}

#[test]
fn malformed_toml_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_global("this is not = valid toml [");

    let error = fixture.load().expect_err("malformed TOML must fail");
    assert!(matches!(error, ConfigError::Parse { .. }));
}

#[test]
fn unknown_fields_are_rejected() {
    let fixture = Fixture::new();
    fixture.write_global("[execution]\nunknown_field = true\n");

    let error = fixture.load().expect_err("unknown field must fail");
    assert!(matches!(error, ConfigError::Parse { .. }));
}

#[test]
fn invalid_trigger_ratio_is_rejected() {
    let fixture = Fixture::new();
    fixture.write_global("[memory.compaction]\ntrigger_ratio = 1.5\n");

    let error = fixture.load().expect_err("invalid ratio must fail");
    assert!(matches!(error, ConfigError::InvalidField { .. }));
    assert!(error.to_string().contains("trigger_ratio"));
}

#[test]
#[cfg(unix)]
fn trust_registry_canonicalizes_paths() {
    let fixture = Fixture::new();
    let link = fixture
        .project_root
        .parent()
        .expect("temp parent")
        .join("link");
    std::os::unix::fs::symlink(&fixture.project_root, &link).expect("create symlink");
    fixture.trust_project(&link);

    let loaded = fixture.load().expect("trusted project");
    assert_eq!(loaded.trust, ProjectTrustState::Trusted);
}

#[test]
fn untrusted_project_does_not_load_local_hooks() {
    let fixture = Fixture::new();
    fixture.write_global(
        "[[hooks.pre_tool_use]]\nrule_id = \"global-deny\"\nmatcher = \"shell_exec\"\n\
         decision = \"deny\"\nreason = \"global policy\"\n",
    );
    fixture.write_local(
        "[[hooks.pre_tool_use]]\nrule_id = \"local-allow\"\nmatcher = \"shell_exec\"\n\
         decision = \"allow\"\n",
    );

    let loaded = fixture.load().expect("untrusted local hooks are ignored");
    assert_eq!(loaded.trust, ProjectTrustState::Untrusted);
    assert_eq!(loaded.config.hooks.pre_tool_use.len(), 1);
    assert_eq!(loaded.config.hooks.pre_tool_use[0].rule_id, "global-deny");
}

#[test]
fn untrusted_project_ignores_malformed_local_hooks() {
    let fixture = Fixture::new();
    fixture.write_local("hooks = \"not-a-table\"\n");

    let loaded = fixture
        .load()
        .expect("untrusted hooks are dropped before parsing");
    assert!(loaded.config.hooks.pre_tool_use.is_empty());
}

#[test]
fn trusted_project_cannot_weaken_global_deny_hook() {
    let fixture = Fixture::new();
    fixture.trust_project(&fixture.project_root);
    fixture.write_global(
        "[[hooks.pre_tool_use]]\nrule_id = \"global-deny\"\nmatcher = \"shell_exec\"\n\
         decision = \"deny\"\n",
    );
    fixture.write_local(
        "[[hooks.pre_tool_use]]\nrule_id = \"local-allow\"\nmatcher = \"shell_exec\"\n\
         decision = \"allow\"\n",
    );

    let error = fixture
        .load()
        .expect_err("weakening a global deny must fail");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("cannot weaken"));
}

#[test]
fn trusted_project_cannot_override_global_hook_by_rule_id() {
    let fixture = Fixture::new();
    fixture.trust_project(&fixture.project_root);
    fixture.write_global(
        "[[hooks.pre_tool_use]]\nrule_id = \"shared\"\nmatcher = \"read_file\"\n\
         decision = \"allow\"\n",
    );
    fixture.write_local(
        "[[hooks.pre_tool_use]]\nrule_id = \"shared\"\nmatcher = \"shell_exec\"\n\
         decision = \"deny\"\n",
    );

    let error = fixture.load().expect_err("rule_id override must fail");
    assert!(matches!(error, ConfigError::Policy { .. }));
    assert!(error.to_string().contains("cannot override"));
}

#[test]
fn trusted_project_may_add_a_stricter_deny_hook() {
    let fixture = Fixture::new();
    fixture.trust_project(&fixture.project_root);
    fixture.write_global(
        "[[hooks.pre_tool_use]]\nrule_id = \"global-deny\"\nmatcher = \"shell_exec\"\n\
         decision = \"deny\"\n",
    );
    fixture.write_local(
        "[[hooks.pre_tool_use]]\nrule_id = \"local-deny-rm\"\nmatcher = \"shell_exec\"\n\
         decision = \"deny\"\n",
    );

    let loaded = fixture.load().expect("stricter local deny is allowed");
    assert_eq!(loaded.trust, ProjectTrustState::Trusted);
    assert_eq!(loaded.config.hooks.pre_tool_use.len(), 2);
    assert!(
        loaded
            .config
            .hooks
            .pre_tool_use
            .iter()
            .all(|rule| rule.decision == HookDecision::Deny)
    );
}

#[test]
fn readme_config_example_deserializes() {
    let readme = include_str!("../../../README.md");
    let start = readme
        .find("```toml")
        .expect("README contains a TOML block");
    let rest = &readme[start + "```toml".len()..];
    let end = rest.find("```").expect("TOML block is terminated");
    let block = &rest[..end];

    let config: Config = toml::from_str(block).expect("README config matches Config");
    config.validate().expect("README config is valid");
}

#[test]
fn session_token_budget_is_optional_and_positive() {
    let default: Config = toml::from_str("[execution]").expect("default execution");
    assert_eq!(default.execution.token_budget, None);
    let limited: Config = toml::from_str("[execution]\ntoken_budget = 200000").expect("budget");
    limited.validate().expect("positive budget");
    assert_eq!(limited.execution.token_budget, Some(200_000));
    let zero: Config = toml::from_str("[execution]\ntoken_budget = 0").expect("zero");
    assert!(matches!(
        zero.validate(),
        Err(ConfigError::InvalidField {
            field: "execution.token_budget",
            ..
        })
    ));
}

#[test]
fn max_turns_defaults_to_unlimited_but_accepts_positive_limits() {
    let config: Config = toml::from_str("[execution]").unwrap();
    assert_eq!(config.execution.max_turns, None);
    for limit in [0, 32] {
        let config: Config = toml::from_str(&format!("[execution]\nmax_turns = {limit}")).unwrap();
        assert_eq!(config.execution.max_turns, Some(limit));
        assert_eq!(config.validate().is_ok(), limit > 0);
    }
}
