#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use dutch_config::{GatewayConfig, ProviderConfig};
use dutch_gateway::{EnvLookupError, GatewayError, HeaderResolver};

fn config() -> GatewayConfig {
    GatewayConfig::default()
}

#[test]
fn header_priority_is_model_over_provider_over_global() {
    let mut config = config();
    config
        .headers
        .insert("X-Test".to_string(), "global".to_string());
    config
        .headers
        .insert("X-Global".to_string(), "global".to_string());
    config.providers.insert(
        "provider-a".to_string(),
        ProviderConfig {
            headers: BTreeMap::from([
                ("X-Test".to_string(), "provider".to_string()),
                ("X-Provider".to_string(), "provider".to_string()),
            ]),
        },
    );
    config.model_headers.insert(
        "gateway/model-a".to_string(),
        BTreeMap::from([
            ("X-Test".to_string(), "model".to_string()),
            ("X-Model".to_string(), "model".to_string()),
        ]),
    );

    let resolver = HeaderResolver::from_config(&config);
    let resolved_headers = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect("resolve headers");

    assert_eq!(
        resolved_headers
            .get("X-Test")
            .expect("x-test")
            .to_str()
            .unwrap(),
        "model"
    );
    assert_eq!(
        resolved_headers
            .get("X-Global")
            .expect("x-global")
            .to_str()
            .unwrap(),
        "global"
    );
    assert_eq!(
        resolved_headers
            .get("X-Provider")
            .expect("x-provider")
            .to_str()
            .unwrap(),
        "provider"
    );
    assert_eq!(
        resolved_headers
            .get("X-Model")
            .expect("x-model")
            .to_str()
            .unwrap(),
        "model"
    );
}

#[test]
fn env_value_is_substituted() {
    let mut config = config();
    config
        .headers
        .insert("X-Env".to_string(), "env:MY_VAR".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let resolved_headers = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|var| {
            assert_eq!(var, "MY_VAR");
            Ok("resolved".to_string())
        })
        .expect("resolve headers");

    assert_eq!(
        resolved_headers
            .get("X-Env")
            .expect("x-env")
            .to_str()
            .unwrap(),
        "resolved"
    );
}

#[test]
fn missing_env_var_is_a_structured_error() {
    let mut config = config();
    config
        .headers
        .insert("X-Missing".to_string(), "env:MISSING_VAR".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Err(EnvLookupError::NotPresent)
        })
        .expect_err("missing env must fail");

    assert!(matches!(
        error,
        GatewayError::MissingEnvVar { header, var }
            if header == "X-Missing" && var == "MISSING_VAR"
    ));
}

#[test]
fn invalid_env_var_is_a_structured_error() {
    let mut config = config();
    config
        .headers
        .insert("X-Bad".to_string(), "env:BAD_VAR".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Err(EnvLookupError::NotUnicode)
        })
        .expect_err("non-unicode env must fail");

    assert!(matches!(error, GatewayError::InvalidEnvVar { .. }));
}

#[test]
fn crlf_in_header_value_is_rejected() {
    let mut config = config();
    config
        .headers
        .insert("X-Bad".to_string(), "value\r\nInjected: evil".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect_err("CRLF value must fail");

    assert!(matches!(error, GatewayError::InvalidHeaderValue { .. }));
}

#[test]
fn crlf_in_header_name_is_rejected() {
    let mut config = config();
    config
        .headers
        .insert("X-Bad\r\nHeader".to_string(), "value".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect_err("CRLF name must fail");

    assert!(matches!(error, GatewayError::InvalidHeaderName { .. }));
}

#[test]
fn empty_env_variable_name_is_rejected() {
    let mut config = config();
    config
        .headers
        .insert("X-Env".to_string(), "env:".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect_err("empty env name must fail");

    assert!(matches!(error, GatewayError::InvalidConfig { .. }));
}

#[test]
fn empty_env_value_is_rejected() {
    let mut config = config();
    config
        .headers
        .insert("X-Env".to_string(), "env:EMPTY_VAR".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let error = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| Ok(String::new()))
        .expect_err("empty env value must fail");

    assert!(matches!(error, GatewayError::InvalidConfig { .. }));
}

#[test]
fn debug_and_display_redact_sensitive_headers() {
    let mut config = config();
    config.redact_headers = vec!["X-Secret".to_string()];
    config
        .headers
        .insert("X-Secret".to_string(), "super-secret".to_string());
    config
        .headers
        .insert("X-Normal".to_string(), "visible".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let resolved_headers = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect("resolve headers");

    let debug = format!("{resolved_headers:?}");
    let display = resolved_headers.to_string();
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("super-secret"));
    assert!(debug.contains("visible"));
    assert!(display.contains("[REDACTED]"));
    assert!(!display.contains("super-secret"));
    assert!(display.contains("visible"));
}

#[test]
fn authorization_is_always_sensitive() {
    let mut config = config();
    config.redact_headers = Vec::new();
    config
        .headers
        .insert("Authorization".to_string(), "Bearer secret".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let resolved_headers = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect("resolve headers");

    assert_eq!(resolved_headers.is_sensitive("Authorization"), Some(true));
    let debug = format!("{resolved_headers:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("Bearer secret"));
}

#[test]
fn header_resolver_debug_does_not_leak_values() {
    let mut config = config();
    config
        .headers
        .insert("X-Secret".to_string(), "super-secret".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let debug = format!("{resolver:?}");
    assert!(debug.contains("X-Secret"));
    assert!(!debug.contains("super-secret"));
}

#[test]
fn resolved_headers_helpers_work() {
    let mut config = config();
    config
        .headers
        .insert("X-Test".to_string(), "value".to_string());

    let resolver = HeaderResolver::from_config(&config);
    let resolved_headers = resolver
        .resolve_with_env("provider-a", "gateway/model-a", &|_| {
            Ok("unused".to_string())
        })
        .expect("resolve headers");

    assert_eq!(resolved_headers.len(), 1);
    assert!(!resolved_headers.is_empty());
    assert_eq!(resolved_headers.iter().count(), 1);
    let map = resolved_headers.to_header_map();
    assert_eq!(
        map.get("x-test").expect("header").to_str().unwrap(),
        "value"
    );
}
