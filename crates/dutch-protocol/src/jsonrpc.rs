use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::ProtocolError;

/// The JSON-RPC 2.0 protocol version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsonRpcVersion;

impl JsonRpcVersion {
    /// Canonical protocol version string.
    pub const VALUE: &'static str = "2.0";

    /// Returns the canonical protocol version string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        Self::VALUE
    }
}

impl Serialize for JsonRpcVersion {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for JsonRpcVersion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        if value == Self::VALUE {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom(format!(
                "jsonrpc must be \"{}\"",
                Self::VALUE
            )))
        }
    }
}

/// JSON-RPC request identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    /// Numeric identifier.
    Number(i64),
    /// String identifier.
    String(String),
}

/// JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JsonRpcError {
    /// Error code.
    pub code: i64,
    /// Error message.
    pub message: String,
    /// Optional structured error data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// JSON-RPC 2.0 request or notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JsonRpcRequest {
    /// Protocol version.
    pub jsonrpc: JsonRpcVersion,
    /// Request id; `None` for notifications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<JsonRpcId>,
    /// Method name.
    pub method: String,
    /// Optional parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    /// Creates a request with an id.
    #[must_use]
    pub fn request(id: JsonRpcId, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JsonRpcVersion,
            id: Some(id),
            method: method.into(),
            params,
        }
    }

    /// Creates a notification without an id.
    #[must_use]
    pub fn notification(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JsonRpcVersion,
            id: None,
            method: method.into(),
            params,
        }
    }

    /// Whether this frame is a notification.
    #[must_use]
    pub const fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

/// JSON-RPC 2.0 response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JsonRpcResponse {
    /// Protocol version.
    pub jsonrpc: JsonRpcVersion,
    /// Request id; may be `None` for errors without a known id.
    #[serde(default)]
    pub id: Option<JsonRpcId>,
    /// Successful result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    /// Creates a successful response.
    #[must_use]
    pub fn success(id: Option<JsonRpcId>, result: Value) -> Self {
        Self {
            jsonrpc: JsonRpcVersion,
            id,
            result: Some(result),
            error: None,
        }
    }

    /// Creates an error response.
    #[must_use]
    pub fn failure(id: Option<JsonRpcId>, error: JsonRpcError) -> Self {
        Self {
            jsonrpc: JsonRpcVersion,
            id,
            result: None,
            error: Some(error),
        }
    }

    /// Whether this response is successful.
    #[must_use]
    pub const fn is_success(&self) -> bool {
        self.result.is_some()
    }

    /// Validates that exactly one of `result` or `error` is present.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::InvalidResponse`] when both fields are set or
    /// both are absent.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match (&self.result, &self.error) {
            (Some(_), None) | (None, Some(_)) => Ok(()),
            _ => Err(ProtocolError::InvalidResponse),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_serializes_as_2_0() {
        assert_eq!(
            serde_json::to_string(&JsonRpcVersion).expect("serialize"),
            "\"2.0\""
        );
    }

    #[test]
    fn version_rejects_unknown_values() {
        let error = serde_json::from_str::<JsonRpcVersion>("\"1.0\"");
        assert!(error.is_err());
    }

    #[test]
    fn request_roundtrips() {
        let request = JsonRpcRequest::request(
            JsonRpcId::Number(7),
            "tools/call",
            Some(json!({"name": "read_file"})),
        );
        let json = serde_json::to_string(&request).expect("serialize");
        let decoded: JsonRpcRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, request);
        assert!(!decoded.is_notification());
    }

    #[test]
    fn notification_omits_id() {
        let notification = JsonRpcRequest::notification("initialized", None);
        let json = serde_json::to_string(&notification).expect("serialize");
        assert!(!json.contains("\"id\""));
        assert!(notification.is_notification());
    }

    #[test]
    fn response_success_roundtrips() {
        let response = JsonRpcResponse::success(
            Some(JsonRpcId::String("req-1".to_string())),
            json!({"ok": true}),
        );
        response.validate().expect("valid response");
        let json = serde_json::to_string(&response).expect("serialize");
        let decoded: JsonRpcResponse = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, response);
    }

    #[test]
    fn response_error_roundtrips() {
        let response = JsonRpcResponse::failure(
            Some(JsonRpcId::Number(1)),
            JsonRpcError {
                code: -32601,
                message: "method not found".to_string(),
                data: None,
            },
        );
        response.validate().expect("valid response");
        let json = serde_json::to_string(&response).expect("serialize");
        let decoded: JsonRpcResponse = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, response);
    }

    #[test]
    fn response_rejects_both_result_and_error() {
        let response = JsonRpcResponse {
            jsonrpc: JsonRpcVersion,
            id: None,
            result: Some(json!(true)),
            error: Some(JsonRpcError {
                code: 1,
                message: "boom".to_string(),
                data: None,
            }),
        };
        assert_eq!(response.validate(), Err(ProtocolError::InvalidResponse));
    }

    #[test]
    fn response_rejects_neither_result_nor_error() {
        let response = JsonRpcResponse {
            jsonrpc: JsonRpcVersion,
            id: None,
            result: None,
            error: None,
        };
        assert_eq!(response.validate(), Err(ProtocolError::InvalidResponse));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let error = serde_json::from_str::<JsonRpcRequest>(
            r#"{"jsonrpc":"2.0","id":1,"method":"x","params":null,"extra":true}"#,
        );
        assert!(error.is_err());
    }

    #[test]
    fn id_supports_numbers_and_strings() {
        let number: JsonRpcId = serde_json::from_str("42").expect("number id");
        let text: JsonRpcId = serde_json::from_str("\"abc\"").expect("string id");
        assert_eq!(number, JsonRpcId::Number(42));
        assert_eq!(text, JsonRpcId::String("abc".to_string()));
    }
}
