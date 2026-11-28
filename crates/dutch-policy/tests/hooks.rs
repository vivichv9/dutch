#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use dutch_config::{HookDecision, HookRule, HooksConfig, MatcherKind};
use dutch_policy::{HookContext, HookPipeline, HookVerdict, PolicyError};
use dutch_protocol::ExecutionMode;
use serde_json::json;

fn context(tool_name: &str) -> HookContext {
    HookContext {
        tool_name: tool_name.to_string(),
        tool_source: "builtin".to_string(),
        arguments: json!({"path": "README.md"}),
        mode: ExecutionMode::Auto,
        agent_id: None,
        workspace_root: None,
    }
}

fn rule(rule_id: &str, matcher: &str, kind: MatcherKind, decision: HookDecision) -> HookRule {
    HookRule {
        rule_id: rule_id.to_string(),
        matcher: matcher.to_string(),
        matcher_kind: kind,
        decision,
        reason: None,
        timeout_ms: None,
        command: None,
        args: Vec::new(),
    }
}

fn script_rule(
    rule_id: &str,
    matcher: &str,
    kind: MatcherKind,
    args: &[&str],
    timeout_ms: u64,
) -> HookRule {
    HookRule {
        rule_id: rule_id.to_string(),
        matcher: matcher.to_string(),
        matcher_kind: kind,
        decision: HookDecision::Allow,
        reason: None,
        timeout_ms: Some(timeout_ms),
        command: Some("sh".to_string()),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
    }
}

#[tokio::test]
async fn declarative_allow_deny_ask_verdicts() {
    let pipeline = HookPipeline::from_hooks(
        &[
            rule(
                "deny-shell",
                "shell_exec",
                MatcherKind::Glob,
                HookDecision::Deny,
            ),
            rule(
                "ask-read",
                "read_file",
                MatcherKind::Glob,
                HookDecision::Ask,
            ),
            rule(
                "allow-list",
                "list_dir",
                MatcherKind::Glob,
                HookDecision::Allow,
            ),
        ],
        &[],
    )
    .expect("compile pipeline");

    let deny = pipeline
        .run_pre_tool_use(&context("shell_exec"))
        .await
        .expect("run deny");
    assert!(matches!(deny, HookVerdict::Deny { .. }));

    let ask = pipeline
        .run_pre_tool_use(&context("read_file"))
        .await
        .expect("run ask");
    assert!(matches!(ask, HookVerdict::Ask { .. }));

    let allow = pipeline
        .run_pre_tool_use(&context("list_dir"))
        .await
        .expect("run allow");
    assert_eq!(allow, HookVerdict::Allow);
}

#[tokio::test]
async fn glob_and_regex_matchers_are_supported() {
    let pipeline = HookPipeline::from_hooks(
        &[
            rule("glob", "*_file", MatcherKind::Glob, HookDecision::Deny),
            rule("regex", "^shell_", MatcherKind::Regex, HookDecision::Ask),
        ],
        &[],
    )
    .expect("compile pipeline");

    assert!(matches!(
        pipeline
            .run_pre_tool_use(&context("read_file"))
            .await
            .expect("glob"),
        HookVerdict::Deny { .. }
    ));
    assert!(matches!(
        pipeline
            .run_pre_tool_use(&context("shell_exec"))
            .await
            .expect("regex"),
        HookVerdict::Ask { .. }
    ));
}

#[tokio::test]
async fn script_allow_deny_ask_and_mutate_args() {
    let cases: [(&str, &[&str], &str); 4] = [
        (
            "allow",
            &["-c", "cat >/dev/null; printf '%s' '{\"type\":\"allow\"}'"],
            "allow",
        ),
        (
            "deny",
            &[
                "-c",
                "cat >/dev/null; printf '%s' '{\"type\":\"deny\",\"reason\":\"script denied\",\"rule_id\":\"script\"}'",
            ],
            "deny",
        ),
        (
            "ask",
            &[
                "-c",
                "cat >/dev/null; printf '%s' '{\"type\":\"ask\",\"prompt_warning\":\"confirm\"}'",
            ],
            "ask",
        ),
        (
            "mutate",
            &[
                "-c",
                "cat >/dev/null; printf '%s' '{\"type\":\"mutate_args\",\"updated_arguments\":{\"path\":\"safe.md\"},\"note\":\"rewritten\"}'",
            ],
            "mutate",
        ),
    ];

    for (rule_id, args, expected) in cases {
        let pipeline = HookPipeline::from_hooks(
            &[script_rule(rule_id, "*", MatcherKind::Glob, args, 5_000)],
            &[],
        )
        .expect("compile pipeline");
        let verdict = pipeline
            .run_pre_tool_use(&context("read_file"))
            .await
            .expect("run script");
        match expected {
            "allow" => assert_eq!(verdict, HookVerdict::Allow),
            "deny" => assert!(matches!(verdict, HookVerdict::Deny { .. })),
            "ask" => assert!(matches!(verdict, HookVerdict::Ask { .. })),
            "mutate" => assert!(matches!(verdict, HookVerdict::MutateArgs { .. })),
            _ => panic!("unknown case"),
        }
    }
}

#[tokio::test]
async fn script_timeout_returns_deny() {
    let pipeline = HookPipeline::from_hooks(
        &[script_rule(
            "slow",
            "*",
            MatcherKind::Glob,
            &["-c", "cat >/dev/null; sleep 10"],
            50,
        )],
        &[],
    )
    .expect("compile pipeline");

    let verdict = pipeline
        .run_pre_tool_use(&context("shell_exec"))
        .await
        .expect("run script");
    let HookVerdict::Deny { reason, rule_id } = verdict else {
        panic!("expected deny");
    };
    assert_eq!(rule_id, "slow");
    assert!(reason.contains("timed out"));
}

#[tokio::test]
async fn script_invalid_output_returns_deny() {
    let pipeline = HookPipeline::from_hooks(
        &[script_rule(
            "bad-output",
            "*",
            MatcherKind::Glob,
            &["-c", "cat >/dev/null; echo not-json"],
            5_000,
        )],
        &[],
    )
    .expect("compile pipeline");

    let verdict = pipeline
        .run_pre_tool_use(&context("shell_exec"))
        .await
        .expect("run script");
    let HookVerdict::Deny { reason, .. } = verdict else {
        panic!("expected deny");
    };
    assert!(reason.contains("invalid hook output"));
}

#[tokio::test]
async fn first_deny_short_circuits() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let marker = temp.path().join("marker");
    let marker_script = format!("cat >/dev/null; touch '{}'", marker.display());

    let pipeline = HookPipeline::from_hooks(
        &[
            rule("deny-first", "*", MatcherKind::Glob, HookDecision::Deny),
            script_rule(
                "never-run",
                "*",
                MatcherKind::Glob,
                &["-c", &marker_script],
                5_000,
            ),
        ],
        &[],
    )
    .expect("compile pipeline");

    let verdict = pipeline
        .run_pre_tool_use(&context("shell_exec"))
        .await
        .expect("run pipeline");
    assert!(matches!(verdict, HookVerdict::Deny { .. }));
    assert!(!marker.exists());
}

#[tokio::test]
async fn ask_is_preserved_after_allow_and_deny_wins() {
    let ask_pipeline = HookPipeline::from_hooks(
        &[
            rule("allow", "*", MatcherKind::Glob, HookDecision::Allow),
            rule("ask", "*", MatcherKind::Glob, HookDecision::Ask),
        ],
        &[],
    )
    .expect("compile pipeline");
    assert!(matches!(
        ask_pipeline
            .run_pre_tool_use(&context("shell_exec"))
            .await
            .expect("run"),
        HookVerdict::Ask { .. }
    ));

    let deny_pipeline = HookPipeline::from_hooks(
        &[
            rule("ask", "*", MatcherKind::Glob, HookDecision::Ask),
            rule("deny", "*", MatcherKind::Glob, HookDecision::Deny),
        ],
        &[],
    )
    .expect("compile pipeline");
    assert!(matches!(
        deny_pipeline
            .run_pre_tool_use(&context("shell_exec"))
            .await
            .expect("run"),
        HookVerdict::Deny { .. }
    ));
}

#[tokio::test]
async fn mutate_args_are_chained() {
    let first = script_rule(
        "first",
        "*",
        MatcherKind::Glob,
        &[
            "-c",
            "cat >/dev/null; printf '%s' '{\"type\":\"mutate_args\",\"updated_arguments\":{\"step\":1},\"note\":\"first\"}'",
        ],
        5_000,
    );
    let second = script_rule(
        "second",
        "*",
        MatcherKind::Glob,
        &[
            "-c",
            "cat >/dev/null; printf '%s' '{\"type\":\"mutate_args\",\"updated_arguments\":{\"step\":2},\"note\":\"second\"}'",
        ],
        5_000,
    );
    let pipeline = HookPipeline::from_hooks(&[first, second], &[]).expect("compile pipeline");

    let verdict = pipeline
        .run_pre_tool_use(&context("shell_exec"))
        .await
        .expect("run");
    let HookVerdict::MutateArgs {
        updated_arguments,
        note,
    } = verdict
    else {
        panic!("expected mutate args");
    };
    assert_eq!(updated_arguments, json!({"step": 2}));
    assert!(note.contains("first"));
    assert!(note.contains("second"));
}

#[tokio::test]
async fn from_config_uses_config_hooks() {
    let config = HooksConfig {
        pre_tool_use: vec![rule(
            "config-deny",
            "shell_exec",
            MatcherKind::Glob,
            HookDecision::Deny,
        )],
        post_tool_use: Vec::new(),
    };
    let pipeline = HookPipeline::from_config(&config).expect("compile");
    assert!(matches!(
        pipeline
            .run_pre_tool_use(&context("shell_exec"))
            .await
            .expect("run"),
        HookVerdict::Deny { .. }
    ));
}

#[test]
fn invalid_matcher_is_reported() {
    let error = HookPipeline::from_hooks(
        &[rule(
            "bad-regex",
            "[",
            MatcherKind::Regex,
            HookDecision::Deny,
        )],
        &[],
    )
    .expect_err("invalid regex must fail");
    assert!(matches!(error, PolicyError::InvalidMatcher { .. }));
}
