use super::{OtelClient, now_nanos, pseudo_hex};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

impl OtelClient {
    pub fn emit_web_event(&self, kind: &str, name: &str, dur_ms: u64, ok: bool, detail: &str) {
        let Some(base) = &self.endpoint else { return };
        let end_ns = now_nanos();
        let start_ns = end_ns.saturating_sub(u128::from(dur_ms) * 1_000_000);
        let trace_id = pseudo_hex(start_ns ^ end_ns ^ 0x9e37_79b9_u128, 32);
        let span_id = pseudo_hex(start_ns ^ end_ns ^ (name.len() as u128), 16);

        if kind == "span" {
            let payload = json!({ "resourceSpans": [{ "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict-web" } }] }, "scopeSpans": [{ "scope": { "name": "edict-web" }, "spans": [{ "traceId": trace_id, "spanId": span_id, "name": name, "kind": 3, "startTimeUnixNano": start_ns.to_string(), "endTimeUnixNano": end_ns.to_string(), "status": { "code": if ok { 1 } else { 2 } }, "attributes": [{ "key": "rum.detail", "value": { "stringValue": detail } }] }] }] }] });
            post_http(base, "/v1/traces", "application/json", &payload.to_string());
        }

        let sev = if ok { "INFO" } else { "ERROR" };
        let msg = if detail.is_empty() {
            format!("{name} ({dur_ms}ms)")
        } else {
            format!("{name} ({dur_ms}ms) {detail}")
        };
        let log_payload = json!({ "resourceLogs": [{ "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict-web" } }] }, "scopeLogs": [{ "scope": { "name": "edict-web" }, "logRecords": [{ "timeUnixNano": end_ns.to_string(), "severityNumber": if ok { 9 } else { 17 }, "severityText": sev, "traceId": trace_id, "spanId": span_id, "body": { "stringValue": msg } }] }] }] });
        post_http(
            base,
            "/v1/logs",
            "application/json",
            &log_payload.to_string(),
        );
    }
}

pub(crate) fn post_http(base_url: &str, path: &str, content_type: &str, body: &str) {
    let stripped = base_url
        .strip_prefix("http://")
        .or_else(|| base_url.strip_prefix("https://"))
        .unwrap_or(base_url);
    let host_port = stripped.split('/').next().unwrap_or("127.0.0.1:4318");
    let Ok(mut addrs) = host_port.to_socket_addrs() else {
        return;
    };
    let Some(addr) = addrs.next() else { return };
    let connect_budget = if addr.ip().is_loopback() {
        Duration::from_millis(25)
    } else {
        Duration::from_millis(200)
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, connect_budget) else {
        return;
    };
    let io_budget = Duration::from_millis(150);
    let _ = stream.set_write_timeout(Some(io_budget));
    let _ = stream.set_read_timeout(Some(io_budget));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_ok() {
        let mut ack = [0u8; 64];
        let _ = stream.read(&mut ack);
    }
}
