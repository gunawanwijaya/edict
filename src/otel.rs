use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct OtelClient {
    endpoint: Option<String>,
    pyroscope: Option<String>,
    trace_id: String,
    root_span_id: String,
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
        out.push(char::from(if nib < 10 {
            b'0' + nib
        } else {
            b'a' + (nib - 10)
        }));
    }
    out
}

fn derive_pyroscope(otel_ep: Option<&str>) -> Option<String> {
    if let Ok(explicit) = std::env::var("EDICT_PYROSCOPE_ENDPOINT") {
        let trimmed = explicit.trim().trim_end_matches('/').to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    let ep = otel_ep?;
    if ep.contains(":4318") {
        Some(ep.replace(":4318", ":4040"))
    } else {
        None
    }
}

impl OtelClient {
    pub fn from_env() -> Self {
        let endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        let pyroscope = derive_pyroscope(endpoint.as_deref());
        let seed = now_nanos() ^ u128::from(std::process::id());
        let trace_id = pseudo_hex(seed, 32);
        let root_span_id = pseudo_hex(seed ^ 0xa5a5_5a5a_u128, 16);
        Self {
            endpoint,
            pyroscope,
            trace_id,
            root_span_id,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(endpoint: Option<String>, pyroscope: Option<String>) -> Self {
        let seed = now_nanos() ^ u128::from(std::process::id());
        Self {
            endpoint,
            pyroscope,
            trace_id: pseudo_hex(seed, 32),
            root_span_id: pseudo_hex(seed ^ 0xa5a5_5a5a_u128, 16),
        }
    }

    pub fn emit_span(&self, name: &str, start_ns: u128, end_ns: u128, ok: bool, attrs: Value) {
        if let Some(base) = &self.endpoint {
            let is_tool = name.starts_with("edict.tool.");
            let is_root = name == "edict.ci" || is_tool;
            let trace_id = if is_tool {
                pseudo_hex(start_ns ^ end_ns ^ 0x517c_c1b7_u128, 32)
            } else {
                self.trace_id.clone()
            };
            let span_id = if name == "edict.ci" {
                self.root_span_id.clone()
            } else {
                pseudo_hex(start_ns ^ end_ns ^ (name.len() as u128), 16)
            };
            let mut span = json!({
                "traceId": trace_id,
                "spanId": span_id,
                "name": name,
                "kind": 1,
                "startTimeUnixNano": start_ns.to_string(),
                "endTimeUnixNano": end_ns.to_string(),
                "status": { "code": if ok { 1 } else { 2 } },
                "attributes": attrs
            });
            if !is_root && let Some(obj) = span.as_object_mut() {
                obj.insert("parentSpanId".to_string(), json!(self.root_span_id));
            }
            let payload = json!({
                "resourceSpans": [{
                    "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] },
                    "scopeSpans": [{ "scope": { "name": "edict" }, "spans": [span] }]
                }]
            });
            post_http(base, "/v1/traces", "application/json", &payload.to_string());
        }

        if let Some(pyro) = &self.pyroscope
            && name != "edict.ci"
        {
            let dur_ns = end_ns.saturating_sub(start_ns);
            // At sampleRate=100 Hz, 1 folded sample = 10_000_000 ns (10 ms) inside Pyroscope.
            let samples = (dur_ns / 10_000_000).max(1);
            let from_sec = start_ns / 1_000_000_000;
            let until_sec = (end_ns / 1_000_000_000).max(from_sec + 1);
            let stack = format!("edict;{} {samples}\n", name.replace('.', ";"));
            let path = format!(
                "/ingest?name=edict&format=folded&units=samples&aggregationType=sum&sampleRate=100&spyName=raw&from={from_sec}&until={until_sec}"
            );
            post_http(pyro, &path, "text/plain", &stack);
        }
    }

    pub fn emit_log(&self, severity: &str, body: &str) {
        let Some(base) = &self.endpoint else { return };
        let sev_num = match severity {
            "ERROR" => 17,
            "WARN" => 13,
            _ => 9,
        };
        let payload = json!({
            "resourceLogs": [{
                "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] },
                "scopeLogs": [{
                    "scope": { "name": "edict" },
                    "logRecords": [{
                        "timeUnixNano": now_nanos().to_string(),
                        "severityNumber": sev_num,
                        "severityText": severity,
                        "traceId": self.trace_id,
                        "spanId": self.root_span_id,
                        "body": { "stringValue": body }
                    }]
                }]
            }]
        });
        post_http(base, "/v1/logs", "application/json", &payload.to_string());
    }

    pub fn emit_web_event(&self, kind: &str, name: &str, dur_ms: u64, ok: bool, detail: &str) {
        let Some(base) = &self.endpoint else { return };
        let end_ns = now_nanos();
        let start_ns = end_ns.saturating_sub(u128::from(dur_ms) * 1_000_000);
        let trace_id = pseudo_hex(start_ns ^ end_ns ^ 0x9e37_79b9_u128, 32);
        let span_id = pseudo_hex(start_ns ^ end_ns ^ (name.len() as u128), 16);

        if kind == "span" {
            let payload = json!({
                "resourceSpans": [{
                    "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict-web" } }] },
                    "scopeSpans": [{
                        "scope": { "name": "edict-web" },
                        "spans": [{
                            "traceId": trace_id,
                            "spanId": span_id,
                            "name": name,
                            "kind": 3,
                            "startTimeUnixNano": start_ns.to_string(),
                            "endTimeUnixNano": end_ns.to_string(),
                            "status": { "code": if ok { 1 } else { 2 } },
                            "attributes": [{ "key": "rum.detail", "value": { "stringValue": detail } }]
                        }]
                    }]
                }]
            });
            post_http(base, "/v1/traces", "application/json", &payload.to_string());
        }

        let sev = if ok { "INFO" } else { "ERROR" };
        let msg = if detail.is_empty() {
            format!("{name} ({dur_ms}ms)")
        } else {
            format!("{name} ({dur_ms}ms) {detail}")
        };
        let log_payload = json!({
            "resourceLogs": [{
                "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict-web" } }] },
                "scopeLogs": [{
                    "scope": { "name": "edict-web" },
                    "logRecords": [{
                        "timeUnixNano": end_ns.to_string(),
                        "severityNumber": if ok { 9 } else { 17 },
                        "severityText": sev,
                        "traceId": trace_id,
                        "spanId": span_id,
                        "body": { "stringValue": msg }
                    }]
                }]
            }]
        });
        post_http(
            base,
            "/v1/logs",
            "application/json",
            &log_payload.to_string(),
        );
    }
}

pub fn timestamp_ns() -> u128 {
    now_nanos()
}

fn post_http(base_url: &str, path: &str, content_type: &str, body: &str) {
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
