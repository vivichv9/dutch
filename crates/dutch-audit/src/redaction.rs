use regex::Regex;
use serde_json::Value;

use crate::AuditError;

const DEFAULT_PATTERNS: &[&str] = &[
    r"(?i)bearer\s+[A-Za-z0-9._~+/=-]+",
    r"(?i)sk-[A-Za-z0-9_-]{16,}",
    r"(?i)(api[_-]?key|access[_-]?token|secret|password|authorization)\s*[:=]\s*[^\s,;]+",
];

const ALWAYS_SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "api_key",
    "token",
    "secret",
    "password",
    "cookie",
    "set-cookie",
];

/// Redacts secrets from strings and JSON values before audit logging.
#[derive(Debug, Clone)]
pub struct RedactionFilter {
    sensitive_keys: Vec<String>,
    patterns: Vec<Regex>,
}

impl RedactionFilter {
    /// Builds a filter from header names and custom regex patterns.
    ///
    /// # Errors
    ///
    /// Returns [`AuditError::InvalidPattern`] when a custom pattern is invalid.
    pub fn new(redact_headers: &[String], custom_patterns: &[String]) -> Result<Self, AuditError> {
        let mut sensitive_keys: Vec<String> = redact_headers
            .iter()
            .map(|key| key.trim().to_ascii_lowercase())
            .collect();
        for key in ALWAYS_SENSITIVE_KEYS {
            if !sensitive_keys.iter().any(|existing| existing == key) {
                sensitive_keys.push((*key).to_string());
            }
        }

        let mut patterns = Vec::new();
        for pattern in DEFAULT_PATTERNS
            .iter()
            .copied()
            .chain(custom_patterns.iter().map(String::as_str))
        {
            let regex = Regex::new(pattern).map_err(|message| AuditError::InvalidPattern {
                pattern: pattern.to_string(),
                message: message.to_string(),
            })?;
            patterns.push(regex);
        }

        Ok(Self {
            sensitive_keys,
            patterns,
        })
    }

    /// Redacts secrets in a string.
    #[must_use]
    pub fn redact_str(&self, input: &str) -> String {
        let mut result = input.to_string();
        for pattern in &self.patterns {
            result = pattern.replace_all(&result, "[REDACTED]").into_owned();
        }
        result
    }

    /// Recursively redacts secrets in a JSON value.
    #[must_use]
    pub fn redact_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.redact_str(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.redact_value(item)).collect())
            }
            Value::Object(map) => {
                let mut result = serde_json::Map::new();
                for (key, value) in map {
                    if self.is_sensitive_key(key) {
                        result.insert(key.clone(), Value::String("[REDACTED]".to_string()));
                    } else {
                        result.insert(key.clone(), self.redact_value(value));
                    }
                }
                Value::Object(result)
            }
            other => other.clone(),
        }
    }

    /// Whether a JSON key is considered sensitive.
    #[must_use]
    pub fn is_sensitive_key(&self, key: &str) -> bool {
        let key = key.trim().to_ascii_lowercase();
        self.sensitive_keys.contains(&key)
    }
}
