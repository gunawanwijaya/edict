use super::{PNG_1X1_B64, WAV_MIN_B64};
use serde_json::{Value, json};

pub(in crate::mcp) fn resource_definitions() -> Vec<Value> {
    let _ = WAV_MIN_B64;
    vec![
        json!({ "uri": "test://static-text", "name": "static-text", "description": "Static text fixture", "mimeType": "text/plain" }),
        json!({ "uri": "test://static-binary", "name": "static-binary", "description": "Static binary fixture", "mimeType": "image/png" }),
        json!({ "uri": "test://watched-resource", "name": "watched-resource", "description": "Subscribable fixture", "mimeType": "text/plain" }),
    ]
}

pub(in crate::mcp) fn resource_templates() -> Vec<Value> {
    vec![json!({
        "uriTemplate": "test://template/{id}/data",
        "name": "template-data",
        "description": "Parameterized fixture template",
        "mimeType": "application/json"
    })]
}

pub(in crate::mcp) fn read_resource(uri: &str) -> Option<Value> {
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

pub(in crate::mcp) fn prompt_definitions() -> Vec<Value> {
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

pub(in crate::mcp) fn get_prompt(name: &str, args: &Value) -> Option<Value> {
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
