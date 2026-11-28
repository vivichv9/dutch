use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use dutch_config::GatewayConfig;
use http::header::{HeaderMap, HeaderName, HeaderValue};

use crate::GatewayError;

/// Result of looking up an environment variable for an `env:` header value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvLookupError {
    /// The variable is not set.
    NotPresent,
    /// The variable is not valid UTF-8.
    NotUnicode,
}

/// Resolves the three-level custom header configuration.
#[derive(Clone)]
pub struct HeaderResolver {
    global: BTreeMap<String, String>,
    providers: BTreeMap<String, BTreeMap<String, String>>,
    model_headers: BTreeMap<String, BTreeMap<String, String>>,
    redact_headers: Vec<String>,
}

impl HeaderResolver {
    /// Builds a resolver from the gateway configuration.
    #[must_use]
    pub fn from_config(config: &GatewayConfig) -> Self {
        Self {
            global: config.headers.clone(),
            providers: config
                .providers
                .iter()
                .map(|(name, provider)| (name.clone(), provider.headers.clone()))
                .collect(),
            model_headers: config.model_headers.clone(),
            redact_headers: config
                .redact_headers
                .iter()
                .map(|name| name.trim().to_ascii_lowercase())
                .collect(),
        }
    }

    /// Resolves headers using the process environment.
    ///
    /// # Errors
    ///
    /// Returns a structured error when an `env:` variable is missing, a header
    /// name is invalid, or a header value contains CR/LF characters.
    pub fn resolve(&self, provider: &str, model_id: &str) -> Result<ResolvedHeaders, GatewayError> {
        self.resolve_with_env(provider, model_id, &|var| {
            std::env::var(var).map_err(|error| match error {
                std::env::VarError::NotPresent => EnvLookupError::NotPresent,
                std::env::VarError::NotUnicode(_) => EnvLookupError::NotUnicode,
            })
        })
    }

    /// Resolves headers using an explicit environment lookup function.
    ///
    /// # Errors
    ///
    /// Returns a structured error when an `env:` variable is missing, a header
    /// name is invalid, or a header value contains CR/LF characters.
    pub fn resolve_with_env(
        &self,
        provider: &str,
        model_id: &str,
        env: &dyn Fn(&str) -> Result<String, EnvLookupError>,
    ) -> Result<ResolvedHeaders, GatewayError> {
        let mut merged: BTreeMap<String, (String, String)> = BTreeMap::new();

        for (name, value) in &self.global {
            merged.insert(name.to_ascii_lowercase(), (name.clone(), value.clone()));
        }
        if let Some(headers) = self.providers.get(provider) {
            for (name, value) in headers {
                merged.insert(name.to_ascii_lowercase(), (name.clone(), value.clone()));
            }
        }
        if let Some(headers) = self.model_headers.get(model_id) {
            for (name, value) in headers {
                merged.insert(name.to_ascii_lowercase(), (name.clone(), value.clone()));
            }
        }

        let mut headers = Vec::with_capacity(merged.len());
        for (_, (name, raw_value)) in merged {
            let value = resolve_env_value(&name, &raw_value, env)?;
            let header_name =
                HeaderName::from_str(&name).map_err(|source| GatewayError::InvalidHeaderName {
                    name: name.clone(),
                    source,
                })?;
            let header_value = HeaderValue::from_str(&value).map_err(|source| {
                GatewayError::InvalidHeaderValue {
                    name: name.clone(),
                    source,
                }
            })?;
            let sensitive = self.is_sensitive(&header_name);
            headers.push((header_name, header_value, sensitive));
        }

        Ok(ResolvedHeaders { headers })
    }

    fn is_sensitive(&self, name: &HeaderName) -> bool {
        const ALWAYS_SENSITIVE: &[&str] = &["authorization", "proxy-authorization", "x-api-key"];
        let lower = name.as_str().to_ascii_lowercase();
        ALWAYS_SENSITIVE.contains(&lower.as_str()) || self.redact_headers.contains(&lower)
    }
}

impl fmt::Debug for HeaderResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeaderResolver")
            .field("global", &self.global.keys().collect::<Vec<_>>())
            .field("providers", &self.providers.keys().collect::<Vec<_>>())
            .field(
                "model_headers",
                &self.model_headers.keys().collect::<Vec<_>>(),
            )
            .field("redact_headers", &self.redact_headers)
            .finish()
    }
}

fn resolve_env_value(
    header: &str,
    value: &str,
    env: &dyn Fn(&str) -> Result<String, EnvLookupError>,
) -> Result<String, GatewayError> {
    let Some(var) = value.strip_prefix("env:") else {
        return Ok(value.to_string());
    };

    if var.is_empty() {
        return Err(GatewayError::InvalidConfig {
            message: format!("header {header:?} has an empty env variable name"),
        });
    }

    match env(var) {
        Ok(value) => {
            if value.is_empty() {
                Err(GatewayError::InvalidConfig {
                    message: format!("environment variable {var:?} for header {header:?} is empty"),
                })
            } else {
                Ok(value)
            }
        }
        Err(EnvLookupError::NotPresent) => Err(GatewayError::MissingEnvVar {
            header: header.to_string(),
            var: var.to_string(),
        }),
        Err(EnvLookupError::NotUnicode) => Err(GatewayError::InvalidEnvVar {
            header: header.to_string(),
            var: var.to_string(),
        }),
    }
}

/// Headers resolved for one provider/model pair.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedHeaders {
    headers: Vec<(HeaderName, HeaderValue, bool)>,
}

impl ResolvedHeaders {
    /// Iterates over `(name, value, sensitive)` triples.
    pub fn iter(&self) -> impl Iterator<Item = (&HeaderName, &HeaderValue, bool)> {
        self.headers
            .iter()
            .map(|(name, value, sensitive)| (name, value, *sensitive))
    }

    /// Returns the value of a header, if present.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        let name = HeaderName::from_str(name).ok()?;
        self.headers
            .iter()
            .find(|(header, _, _)| header == name)
            .map(|(_, value, _)| value)
    }

    /// Whether a header is marked sensitive.
    #[must_use]
    pub fn is_sensitive(&self, name: &str) -> Option<bool> {
        let name = HeaderName::from_str(name).ok()?;
        self.headers
            .iter()
            .find(|(header, _, _)| header == name)
            .map(|(_, _, sensitive)| *sensitive)
    }

    /// Converts the headers to an `http::HeaderMap`.
    #[must_use]
    pub fn to_header_map(&self) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value, _) in &self.headers {
            map.insert(name.clone(), value.clone());
        }
        map
    }

    /// Number of headers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.headers.len()
    }

    /// Whether there are no headers.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }
}

impl fmt::Debug for ResolvedHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for (name, value, sensitive) in &self.headers {
            let value_repr = if *sensitive {
                "[REDACTED]".to_string()
            } else {
                String::from_utf8_lossy(value.as_bytes()).into_owned()
            };
            list.entry(&(name.as_str(), value_repr));
        }
        list.finish()
    }
}

impl fmt::Display for ResolvedHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, value, sensitive)) in self.headers.iter().enumerate() {
            if index > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{name}: ")?;
            if *sensitive {
                f.write_str("[REDACTED]")?;
            } else {
                f.write_str(&String::from_utf8_lossy(value.as_bytes()))?;
            }
        }
        Ok(())
    }
}
