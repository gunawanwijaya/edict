use super::sse::{SessionHub, finish_sse_stream, write_sse_chunk, write_sse_headers};
use crate::mcp::fixtures;
use crate::mcp::rpc::handle_jsonrpc_ext;
use crate::mcp::upstream::UpstreamPool;
use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use tiny_http::Request;

pub(in crate::mcp::http) fn serve_mcp_sse_post(
    req: Request,
    parsed: Value,
    session_id: String,
    project: &Path,
    edict_dir: &Path,
    upstreams: &UpstreamPool,
    hub: &SessionHub,
) {
    let mut writer = req.into_writer();
    if write_sse_headers(&mut writer, &session_id).is_err() {
        return;
    }
    if fixtures::enabled(project)
        && parsed.get("method").and_then(Value::as_str) == Some("tools/call")
        && parsed.pointer("/params/name").and_then(Value::as_str) == Some("test_reconnection")
    {
        let resumed = json!({
            "jsonrpc": "2.0",
            "id": parsed.get("id").cloned().unwrap_or(Value::Null),
            "result": { "content": [{ "type": "text", "text": "Reconnection test completed successfully" }] }
        });
        let ev_id = hub.stage_resume(resumed);
        let _ = write_sse_chunk(&mut writer, &format!("id: {ev_id}\nretry: 500\ndata: \n\n"));
        let _ = finish_sse_stream(&mut writer);
        return;
    }
    let otel = OtelClient::from_env();
    let maybe_resp = match EdictStore::load_or_empty(edict_dir) {
        Ok(store) => {
            let mut seq = 0_u64;
            let writer_cell = Mutex::new(&mut writer);
            let mut on_notify = |n: &Value| {
                let s = n.to_string();
                otel.emit_log("INFO", &s);
                seq += 1;
                if let Ok(mut w) = writer_cell.lock() {
                    let _ =
                        write_sse_chunk(*w, &format!("event: message\nid: n-{seq}\ndata: {s}\n\n"));
                }
            };
            let mut call_client = |m: &str, p: Value| {
                let mut w = writer_cell
                    .lock()
                    .map_err(|_| "writer poisoned".to_string())?;
                hub.call_over_sse(*w, m, p)
            };
            handle_jsonrpc_ext(
                &parsed,
                project,
                edict_dir,
                &store,
                &otel,
                upstreams,
                &mut on_notify,
                &mut call_client,
            )
        }
        Err(e) => Some(json!({ "error": e })),
    };
    if let Some(resp_val) = maybe_resp {
        let out_line = resp_val.to_string();
        println!("{out_line}");
        let _ = io::stdout().flush();
        let _ = write_sse_chunk(
            &mut writer,
            &format!("event: message\nid: final\ndata: {out_line}\n\n"),
        );
    }
    let _ = finish_sse_stream(&mut writer);
}
