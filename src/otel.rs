mod web_transport;

pub(crate) use web_transport::post_http;

use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct OtelClient {
    endpoint: Option<String>,
    pyroscope: Option<String>,
    trace_id: String,
    root_span_id: String,
}

pub(super) fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub(super) fn pseudo_hex(seed: u128, len: usize) -> String {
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
        Self {
            endpoint,
            pyroscope,
            trace_id: pseudo_hex(seed, 32),
            root_span_id: pseudo_hex(seed ^ 0xa5a5_5a5a_u128, 16),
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
                "traceId": trace_id, "spanId": span_id, "name": name, "kind": 1,
                "startTimeUnixNano": start_ns.to_string(), "endTimeUnixNano": end_ns.to_string(),
                "status": { "code": if ok { 1 } else { 2 } }, "attributes": attrs
            });
            if !is_root && let Some(obj) = span.as_object_mut() {
                obj.insert("parentSpanId".to_string(), json!(self.root_span_id));
            }
            let payload = json!({ "resourceSpans": [{ "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] }, "scopeSpans": [{ "scope": { "name": "edict" }, "spans": [span] }] }] });
            post_http(base, "/v1/traces", "application/json", &payload.to_string());
        }
        if let Some(pyro) = &self.pyroscope
            && name != "edict.ci"
        {
            let samples = (end_ns.saturating_sub(start_ns) / 10_000_000).max(1);
            let from_sec = start_ns / 1_000_000_000;
            let until_sec = (end_ns / 1_000_000_000).max(from_sec + 1);
            let path = format!(
                "/ingest?name=edict&format=folded&units=samples&aggregationType=sum&sampleRate=100&spyName=raw&from={from_sec}&until={until_sec}"
            );
            post_http(
                pyro,
                &path,
                "text/plain",
                &format!("edict;{} {samples}\n", name.replace('.', ";")),
            );
        }
    }

    pub fn emit_log(&self, severity: &str, body: &str) {
        let Some(base) = &self.endpoint else { return };
        let sev_num = match severity {
            "ERROR" => 17,
            "WARN" => 13,
            _ => 9,
        };
        let payload = json!({ "resourceLogs": [{ "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "edict" } }] }, "scopeLogs": [{ "scope": { "name": "edict" }, "logRecords": [{ "timeUnixNano": now_nanos().to_string(), "severityNumber": sev_num, "severityText": severity, "traceId": self.trace_id, "spanId": self.root_span_id, "body": { "stringValue": body } }] }] }] });
        post_http(base, "/v1/logs", "application/json", &payload.to_string());
    }
}

pub fn timestamp_ns() -> u128 {
    now_nanos()
}
