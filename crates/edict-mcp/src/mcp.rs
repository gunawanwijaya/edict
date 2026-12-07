mod canon;
mod fixtures;
mod http;
mod rpc;
mod upstream;

#[cfg(test)]
pub(crate) use http::serve_http_loop;
#[cfg(test)]
pub(crate) use rpc::handle_jsonrpc;
pub(crate) use upstream::UpstreamPool;

use crate::model::EdictStore;
use crate::otel::OtelClient;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use tiny_http::Server;

pub(super) fn emit_mcp_event(stdio_mode: bool, payload: Value) {
    let line = payload.to_string();
    if stdio_mode {
        let mut err = io::stderr();
        let _ = writeln!(err, "{line}");
        let _ = err.flush();
    } else {
        let mut out = io::stdout();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[cfg(any(unix, windows))]
fn install_signal_handler(server: &Arc<Server>, shutting_down: &Arc<AtomicBool>, stdio_mode: bool) {
    let srv = Arc::clone(server);
    let flag = Arc::clone(shutting_down);
    let _ = ctrlc::set_handler(move || {
        if !flag.swap(true, Ordering::SeqCst) {
            emit_mcp_event(
                stdio_mode,
                json!({
                    "event": "edict.mcp.draining",
                    "mode": if stdio_mode { "stdio" } else { "http" }
                }),
            );
            srv.unblock();
        }
    });
}

#[cfg(not(any(unix, windows)))]
fn install_signal_handler(
    _server: &Arc<Server>,
    _shutting_down: &Arc<AtomicBool>,
    _stdio_mode: bool,
) {
}

pub fn run_mcp(project: &Path, edict_dir: &Path, stdio_mode: bool) -> Result<(), String> {
    let server = http::bind_http_server()?;
    let shutting_down = Arc::new(AtomicBool::new(false));
    let upstreams = Arc::new(UpstreamPool::default());
    install_signal_handler(&server, &shutting_down, stdio_mode);

    if !stdio_mode {
        http::serve_http_loop(
            server,
            shutting_down,
            project.to_path_buf(),
            edict_dir.to_path_buf(),
            false,
            Arc::clone(&upstreams),
        );
        upstreams.shutdown();
        emit_mcp_event(
            false,
            json!({ "event": "edict.mcp.stopped", "mode": "http" }),
        );
        return Ok(());
    }

    let srv_bg = Arc::clone(&server);
    let flag_bg = Arc::clone(&shutting_down);
    let p_bg = project.to_path_buf();
    let e_bg = edict_dir.to_path_buf();
    let up_bg = Arc::clone(&upstreams);
    let http_handle =
        thread::spawn(move || http::serve_http_loop(srv_bg, flag_bg, p_bg, e_bg, true, up_bg));

    let otel = OtelClient::from_env();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        if let (Ok(req), Ok(store)) = (
            serde_json::from_str::<Value>(&line),
            EdictStore::load_or_empty(edict_dir),
        ) {
            let mut emit_notify = |n: &Value| {
                let _ = writeln!(stdout, "{n}");
                let _ = stdout.flush();
            };
            let mut no_client = |_: &str, _: Value| Err("Client RPC requires SSE".to_string());
            if let Some(resp) = rpc::handle_jsonrpc_ext(
                &req,
                project,
                edict_dir,
                &store,
                &otel,
                &upstreams,
                &mut emit_notify,
                &mut no_client,
            ) {
                let _ = writeln!(stdout, "{resp}");
                let _ = stdout.flush();
            }
        }
        if shutting_down.load(Ordering::SeqCst) {
            break;
        }
    }

    shutting_down.store(true, Ordering::SeqCst);
    server.unblock();
    let _ = http_handle.join();
    upstreams.shutdown();
    let _ = stdout.flush();
    emit_mcp_event(
        true,
        json!({ "event": "edict.mcp.stopped", "mode": "stdio" }),
    );
    Ok(())
}
