use serde_json::{Value, json};
use std::path::Path;
use std::thread;
use std::time::Duration;

const PNG_1X1_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
const WAV_MIN_B64: &str = "UklGRiQAAABXQVZFZm10IBAAAAABAAEARKwAAIhYAQACABAAZGF0YQAAAAA=";

pub(super) type ClientCaller<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value, String>;

pub(super) fn enabled(project: &Path) -> bool {
    std::env::var("EDICT_CONFORMANCE_FIXTURES").is_ok_and(|v| v == "1")
        || project.join(".edict/.fixtures").exists()
}

pub(super) fn resource_definitions() -> Vec<Value> {
    vec![
        json!({ "uri": "test://static-text", "name": "static-text", "description": "Static text fixture", "mimeType": "text/plain" }),
        json!({ "uri": "test://static-binary", "name": "static-binary", "description": "Static binary fixture", "mimeType": "image/png" }),
        json!({ "uri": "test://watched-resource", "name": "watched-resource", "description": "Subscribable fixture", "mimeType": "text/plain" }),
    ]
}

pub(super) fn resource_templates() -> Vec<Value> {
    vec![json!({
        "uriTemplate": "test://template/{id}/data",
        "name": "template-data",
        "description": "Parameterized fixture template",
        "mimeType": "application/json"
    })]
}

pub(super) fn read_resource(uri: &str) -> Option<Value> {
    match uri {
        "test://static-text" | "test://watched-resource" => Some(json!({
            "contents": [{ "uri": uri, "mimeType": "text/plain", "text": "This is the content of the static text resource." }]
        })),
        "test://static-binary" => Some(json!({
            "contents": [{ "uri": uri, "mimeType": "image/png", "blob": PNG_1X1_B64 }]
        })),
        _ => {
            let id = uri
                .strip_prefix("test://template/")?
                .strip_suffix("/data")?;
            let body =
                json!({ "id": id, "templateTest": true, "data": format!("Data for ID: {id}") });
            Some(
                json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": body.to_string() }] }),
            )
        }
    }
}

pub(super) fn prompt_definitions() -> Vec<Value> {
    vec![
        json!({ "name": "test_simple_prompt", "description": "Simple prompt fixture" }),
        json!({
            "name": "test_prompt_with_arguments",
            "description": "Parameterized prompt fixture",
            "arguments": [
                { "name": "arg1", "description": "First argument", "required": true },
                { "name": "arg2", "description": "Second argument", "required": true }
            ]
        }),
        json!({
            "name": "test_prompt_with_embedded_resource",
            "description": "Embedded resource prompt fixture",
            "arguments": [{ "name": "resourceUri", "description": "Resource URI", "required": true }]
        }),
        json!({ "name": "test_prompt_with_image", "description": "Image prompt fixture" }),
    ]
}

pub(super) fn get_prompt(name: &str, args: &Value) -> Option<Value> {
    match name {
        "test_simple_prompt" => Some(json!({
            "messages": [{ "role": "user", "content": { "type": "text", "text": "This is a simple prompt for testing." } }]
        })),
        "test_prompt_with_arguments" => {
            let a1 = args.get("arg1").and_then(Value::as_str).unwrap_or("");
            let a2 = args.get("arg2").and_then(Value::as_str).unwrap_or("");
            Some(json!({
                "messages": [{ "role": "user", "content": { "type": "text", "text": format!("Prompt with arguments: arg1='{a1}', arg2='{a2}'") } }]
            }))
        }
        "test_prompt_with_embedded_resource" => {
            let uri = args
                .get("resourceUri")
                .and_then(Value::as_str)
                .unwrap_or("test://example-resource");
            Some(json!({
                "messages": [
                    { "role": "user", "content": { "type": "resource", "resource": { "uri": uri, "mimeType": "text/plain", "text": "Embedded resource content for testing." } } },
                    { "role": "user", "content": { "type": "text", "text": "Please process the embedded resource above." } }
                ]
            }))
        }
        "test_prompt_with_image" => Some(json!({
            "messages": [
                { "role": "user", "content": { "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" } },
                { "role": "user", "content": { "type": "text", "text": "Please analyze the image above." } }
            ]
        })),
        _ => None,
    }
}

pub(super) fn tool_definitions() -> Vec<Value> {
    let empty = json!({ "type": "object", "properties": {} });
    vec![
        json!({ "name": "test_simple_text", "description": "Simple text fixture", "inputSchema": empty }),
        json!({ "name": "test_image_content", "description": "Image content fixture", "inputSchema": empty }),
        json!({ "name": "test_audio_content", "description": "Audio content fixture", "inputSchema": empty }),
        json!({ "name": "test_embedded_resource", "description": "Embedded resource fixture", "inputSchema": empty }),
        json!({ "name": "test_multiple_content_types", "description": "Mixed content fixture", "inputSchema": empty }),
        json!({ "name": "test_tool_with_logging", "description": "Logging stream fixture", "inputSchema": empty }),
        json!({ "name": "test_error_handling", "description": "Error reporting fixture", "inputSchema": empty }),
        json!({ "name": "test_tool_with_progress", "description": "Progress stream fixture", "inputSchema": empty }),
        json!({ "name": "test_reconnection", "description": "SSE disconnect/resume fixture", "inputSchema": empty }),
        json!({ "name": "test_sampling", "description": "Client LLM sampling fixture", "inputSchema": { "type": "object", "properties": { "prompt": { "type": "string" } }, "required": ["prompt"] } }),
        json!({ "name": "test_elicitation", "description": "Client elicitation fixture", "inputSchema": { "type": "object", "properties": { "message": { "type": "string" } }, "required": ["message"] } }),
        json!({ "name": "test_elicitation_sep1034_defaults", "description": "SEP-1034 defaults fixture", "inputSchema": empty }),
        json!({ "name": "test_elicitation_sep1330_enums", "description": "SEP-1330 enums fixture", "inputSchema": empty }),
        json!({
            "name": "json_schema_2020_12_tool",
            "description": "Tool with JSON Schema 2020-12 features",
            "inputSchema": {
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "$defs": { "address": { "type": "object", "properties": { "street": { "type": "string" }, "city": { "type": "string" } } } },
                "properties": { "name": { "type": "string" }, "address": { "$ref": "#/$defs/address" } },
                "additionalProperties": false
            }
        }),
    ]
}

fn elicit(call_client: ClientCaller<'_>, message: &str, schema: Value) -> Value {
    match call_client(
        "elicitation/create",
        json!({ "message": message, "requestedSchema": schema }),
    ) {
        Ok(v) => {
            json!({ "content": [{ "type": "text", "text": format!("Elicitation completed: {}", v["result"]) }] })
        }
        Err(e) => json!({ "isError": true, "content": [{ "type": "text", "text": e }] }),
    }
}

pub(super) fn call_tool(
    name: &str,
    params: &Value,
    on_notify: &mut dyn FnMut(&Value),
    call_client: ClientCaller<'_>,
) -> Option<Value> {
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match name {
        "test_simple_text" | "json_schema_2020_12_tool" => Some(
            json!({ "content": [{ "type": "text", "text": "This is a simple text response for testing." }] }),
        ),
        "test_image_content" => Some(
            json!({ "content": [{ "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" }] }),
        ),
        "test_audio_content" => Some(
            json!({ "content": [{ "type": "audio", "data": WAV_MIN_B64, "mimeType": "audio/wav" }] }),
        ),
        "test_embedded_resource" => Some(
            json!({ "content": [{ "type": "resource", "resource": { "uri": "test://embedded-resource", "mimeType": "text/plain", "text": "This is an embedded resource content." } }] }),
        ),
        "test_multiple_content_types" => Some(json!({
            "content": [
                { "type": "text", "text": "Multiple content types test:" },
                { "type": "image", "data": PNG_1X1_B64, "mimeType": "image/png" },
                { "type": "resource", "resource": { "uri": "test://mixed-content-resource", "mimeType": "application/json", "text": "{\"test\":\"data\",\"value\":123}" } }
            ]
        })),
        "test_tool_with_logging" => {
            for (i, msg) in [
                "Tool execution started",
                "Tool processing data",
                "Tool execution completed",
            ]
            .iter()
            .enumerate()
            {
                if i > 0 {
                    thread::sleep(Duration::from_millis(25));
                }
                on_notify(
                    &json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": { "level": "info", "logger": "conformance", "data": msg } }),
                );
            }
            Some(json!({ "content": [{ "type": "text", "text": "Logging tool finished" }] }))
        }
        "test_error_handling" => Some(
            json!({ "isError": true, "content": [{ "type": "text", "text": "This tool intentionally returns an error for testing" }] }),
        ),
        "test_tool_with_progress" => {
            if let Some(tok) = params.pointer("/_meta/progressToken") {
                for (i, p) in [0_u64, 50, 100].iter().enumerate() {
                    if i > 0 {
                        thread::sleep(Duration::from_millis(25));
                    }
                    on_notify(
                        &json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progressToken": tok, "progress": p, "total": 100 } }),
                    );
                }
            }
            Some(json!({ "content": [{ "type": "text", "text": "Progress tool finished" }] }))
        }
        "test_reconnection" => Some(
            json!({ "content": [{ "type": "text", "text": "Reconnection test completed successfully" }] }),
        ),
        "test_sampling" => {
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
            Some(
                match call_client(
                    "sampling/createMessage",
                    json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": prompt } }], "maxTokens": 100 }),
                ) {
                    Ok(v) => {
                        json!({ "content": [{ "type": "text", "text": format!("LLM response: {}", v.pointer("/result/content/text").and_then(Value::as_str).unwrap_or("ok")) }] })
                    }
                    Err(e) => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": e }] })
                    }
                },
            )
        }
        "test_elicitation" => Some(elicit(
            call_client,
            args.get("message").and_then(Value::as_str).unwrap_or(""),
            json!({
                "type": "object",
                "properties": { "username": { "type": "string", "description": "User's response" }, "email": { "type": "string", "description": "User's email address" } },
                "required": ["username", "email"]
            }),
        )),
        "test_elicitation_sep1034_defaults" => Some(elicit(
            call_client,
            "Confirm defaults",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "default": "John Doe" },
                    "age": { "type": "integer", "default": 30 },
                    "score": { "type": "number", "default": 95.5 },
                    "status": { "type": "string", "enum": ["active", "inactive", "pending"], "default": "active" },
                    "verified": { "type": "boolean", "default": true }
                }
            }),
        )),
        "test_elicitation_sep1330_enums" => Some(elicit(
            call_client,
            "Select enum options",
            json!({
                "type": "object",
                "properties": {
                    "untitledSingle": { "type": "string", "enum": ["option1", "option2", "option3"] },
                    "titledSingle": { "type": "string", "oneOf": [{ "const": "value1", "title": "First Option" }, { "const": "value2", "title": "Second Option" }] },
                    "legacyEnum": { "type": "string", "enum": ["opt1", "opt2", "opt3"], "enumNames": ["Option One", "Option Two", "Option Three"] },
                    "untitledMulti": { "type": "array", "items": { "type": "string", "enum": ["option1", "option2", "option3"] } },
                    "titledMulti": { "type": "array", "items": { "anyOf": [{ "const": "value1", "title": "First Choice" }, { "const": "value2", "title": "Second Choice" }] } }
                }
            }),
        )),
        _ => None,
    }
}
