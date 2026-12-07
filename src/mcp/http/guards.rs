use std::io::Read;
use std::sync::Arc;
use tiny_http::{Header, Request, Response, Server};

const MCP_PORT_START: u16 = 4200;
const MCP_PORT_END: u16 = 4299;

include!("../../../.cache/ui/ui_csp.rs");

pub(super) fn respond_with_ct<R: Read>(req: Request, mut resp: Response<R>, ct: &str) {
    let headers = [
        ("Content-Type", ct),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Cross-Origin-Embedder-Policy", "require-corp"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
        ("Content-Security-Policy", UI_CSP),
    ];
    for (k, v) in headers {
        if let Ok(h) = Header::from_bytes(k, v) {
            resp = resp.with_header(h);
        }
    }
    let _ = req.respond(resp);
}

pub(super) fn respond_mcp_json(req: Request, body: String, session_id: &str) {
    let mut resp = Response::from_string(body);
    if let Ok(h) = Header::from_bytes("mcp-session-id", session_id) {
        resp = resp.with_header(h);
    }
    respond_with_ct(req, resp, "application/json");
}

fn is_loopback_authority(val: &str) -> bool {
    let trimmed = val.trim();
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        trimmed.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

pub(super) fn check_mcp_dns_rebinding(req: &Request) -> Result<(), &'static str> {
    let mut saw_host = false;
    for h in req.headers() {
        if h.field.equiv("Host") {
            saw_host = true;
            if !is_loopback_authority(h.value.as_str()) {
                return Err("DNS_REBINDING_BLOCKED: non-loopback Host header rejected");
            }
        }
        if h.field.equiv("Origin") {
            let origin = h.value.as_str().trim();
            let authority = origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
                .unwrap_or("");
            if authority.is_empty() || !is_loopback_authority(authority) {
                return Err("DNS_REBINDING_BLOCKED: non-loopback Origin header rejected");
            }
        }
    }
    if !saw_host {
        return Err("DNS_REBINDING_BLOCKED: missing Host header");
    }
    Ok(())
}

pub(super) fn check_csrf(req: &Request) -> Result<(), &'static str> {
    let mut has_token = false;
    for h in req.headers() {
        if h.field.equiv("Sec-Fetch-Site") && h.value.as_str() == "cross-site" {
            return Err("CSRF_REJECTED: cross-site request blocked");
        }
        if h.field.equiv("X-Edict-CSRF") && h.value.as_str() == "1" {
            has_token = true;
        }
    }
    if has_token {
        Ok(())
    } else {
        Err("CSRF_REJECTED: missing X-Edict-CSRF: 1 header")
    }
}

pub(super) fn header_val(req: &Request, name: &'static str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().trim().to_string())
}

pub(in crate::mcp) fn bind_http_server() -> Result<Arc<Server>, String> {
    if let Ok(raw) = std::env::var("EDICT_MCP_PORT")
        && let Ok(port) = raw.trim().parse::<u16>()
    {
        return Server::http(("127.0.0.1", port))
            .map(Arc::new)
            .map_err(|e| format!("EDICT_IO_ERROR: failed to bind 127.0.0.1:{port}: {e}"));
    }

    let mut last_err = String::new();
    for port in MCP_PORT_START..=MCP_PORT_END {
        match Server::http(("127.0.0.1", port)) {
            Ok(srv) => return Ok(Arc::new(srv)),
            Err(e) => last_err = e.to_string(),
        }
    }

    Err(format!(
        "EDICT_IO_ERROR: all MCP ports 127.0.0.1:{MCP_PORT_START}..={MCP_PORT_END} exhausted (last error: {last_err})"
    ))
}
