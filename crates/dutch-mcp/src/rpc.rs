//! Small JSON-RPC helpers shared by all transports.

use dutch_protocol::{JsonRpcId, JsonRpcResponse};
use serde_json::Value;

/// Extracts a JSON-RPC response with the given id from a decoded value.
///
/// Server-to-client requests and notifications are ignored; they carry a
/// `method` field and neither `result` nor `error`.
#[must_use]
pub(crate) fn response_for(value: &Value, id: &JsonRpcId) -> Option<JsonRpcResponse> {
    let object = value.as_object()?;
    if !object.contains_key("result") && !object.contains_key("error") {
        return None;
    }
    let response: JsonRpcResponse = serde_json::from_value(value.clone()).ok()?;
    response.validate().ok()?;
    (response.id.as_ref() == Some(id)).then_some(response)
}

/// Extracts a response with the given id from a raw JSON line.
#[must_use]
pub(crate) fn response_from_line(line: &str, id: &JsonRpcId) -> Option<JsonRpcResponse> {
    let value: Value = serde_json::from_str(line).ok()?;
    response_for(&value, id)
}
