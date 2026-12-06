use serde_json::{json, Value};
use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct OtelClient {
    endpoint: Option<String>,
    trace_id: String,
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn pseudo_hex(seed: u128, len: usize) -> String {
    let mut x = seed ^ 0x9e37_79b9_7f4a_7c15_u128;
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let nib = (x & 0xf) as u8;
        out.push(char::from(if nib < 10 { b'0' + nib } else { b'a' + (nib - 10) }));
    }
    out
}

impl OtelClient {
    pub fn from_env() -> Self {
        let endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        let trace_id = pseudo_hex(now_nanos() ^ u128::from(std::process::id()), 32);
        Self { endpoint, trace_id }
    }

    pub fn emit_span(&self, name: &str, start_ns: u128, end_ns: u128, ok: bool, attrs: Value) {
        let Some(base) = &self.endpoint else { return };
        let span_id = pseudo_hex(start_ns ^ end_ns, 16);
        let payload = json!({
            "resourceSpans": [{
                "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] },
                "scopeSpans": [{
                    "scope": { "name": "edict" },
                    "spans": [{
                        "traceId": self.trace_id,
                        "spanId": span_id,
                        "name": name,
                        "kind": 1,
                        "startTimeUnixNano": start_ns.to_string(),
                        "endTimeUnixNano": end_ns.to_string(),
                        "status": { "code": if ok { 1 } else { 2 } },
                        "attributes": attrs
                    }]
                }]
            }]
        });
        post_otlp_json(base, "/v1/traces", &payload);
    }

    pub fn emit_log(&self, severity: &str, body: &str) {
        let Some(base) = &self.endpoint else { return };
        let ts = now_nanos().to_string();
        let payload = json!({
            "resourceLogs": [{
                "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] },
                "scopeLogs": [{
                    "logRecords": [{
                        "timeUnixNano": ts,
                        "severityText": severity,
                        "traceId": self.trace_id,
                        "body": { "stringValue": body }
                    }]
                }]
            }]
        });
        post_otlp_json(base, "/v1/logs", &payload);
    }
}

pub fn timestamp_ns() -> u128 {
    now_nanos()
}

fn post_otlp_json(base_url: &str, path: &str, payload: &Value) {
    let stripped = base_url
        .strip_prefix("http://")
        .unwrap_or(base_url);
    let host_port = stripped.split('/').next().unwrap_or("127.0.0.1:4318");
    let body = payload.to_string();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if let Ok(mut stream) = TcpStream::connect(host_port) {
        let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
        let _ = stream.write_all(req.as_bytes());
    }
}
