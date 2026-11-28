use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ProtocolError;

macro_rules! uuid_id {
    ($name:ident) => {
        /// Strongly typed UUID identifier.
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Creates a new random identifier.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// Wraps an existing UUID.
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// Returns the inner UUID.
            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl From<Uuid> for $name {
            fn from(uuid: Uuid) -> Self {
                Self(uuid)
            }
        }

        impl From<$name> for Uuid {
            fn from(id: $name) -> Self {
                id.0
            }
        }
    };
}

uuid_id!(SessionId);
uuid_id!(AgentId);

/// Identifier of a model tool call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CallId(String);

impl CallId {
    /// Creates a new random call identifier.
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    /// Creates a call identifier from a UUID.
    #[must_use]
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid.to_string())
    }

    /// Parses and validates a call identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidCallId`] when the value is empty, longer
    /// than 128 bytes or contains a non-ASCII-graphic character.
    pub fn parse(value: impl Into<String>) -> Result<Self, ProtocolError> {
        let value = value.into();
        let valid =
            !value.is_empty() && value.len() <= 128 && value.chars().all(|c| c.is_ascii_graphic());
        if valid {
            Ok(Self(value))
        } else {
            Err(ProtocolError::InvalidCallId(value))
        }
    }

    /// Returns the identifier as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for CallId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for CallId {
    type Err = ProtocolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_is_unique_and_displayable() {
        let first = SessionId::new();
        let second = SessionId::new();
        assert_ne!(first, second);
        assert_eq!(first.to_string().len(), 36);
    }

    #[test]
    fn call_id_accepts_graphic_characters() {
        let id = CallId::parse("call_abc-123").expect("valid call id");
        assert_eq!(id.as_str(), "call_abc-123");
    }

    #[test]
    fn call_id_rejects_empty_and_control_characters() {
        assert!(CallId::parse("").is_err());
        assert!(CallId::parse("call\nid").is_err());
        assert!(CallId::parse("call id").is_err());
    }

    #[test]
    fn call_id_rejects_overlong_values() {
        assert!(CallId::parse("a".repeat(129)).is_err());
    }
}
