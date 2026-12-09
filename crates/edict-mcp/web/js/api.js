// @ts-check

/**
 * @typedef {{ project?: string, mode: string, mcp_http: boolean, vcs: string, dirty?: boolean, version?: string, git_sha?: string }} MetaResp
 * @typedef {{ source: string, line: number, toggle: number, raw: string }} RowCoord
 * @typedef {RowCoord & { id: string, severity: string, include: string, title: string, remediation: string }} LawSummary
 * @typedef {RowCoord & { id: string, cmd: string[], timeout_sec: number }} GateSummary
 * @typedef {RowCoord & { kind: string, file: string, max: number }} RatchetSummary
 * @typedef {RowCoord & { id: string, min: number, max: number }} FactSummary
 * @typedef {RowCoord & { name: string, description: string, cmd: string[] }} ToolSummary
 * @typedef {{ state: string, conformance?: string, protocol_version?: string, tool_count?: number, error?: string }} UpstreamStatus
 * @typedef {RowCoord & { id: string, description: string, cmd: string[], allow: string[], status?: UpstreamStatus }} UpstreamSummary
 * @typedef {RowCoord & { seq: number, summary: string, reason: string, tradeoffs: string, ts: string }} DecisionSummary
 * @typedef {{ schema?: string, root_file?: string, uninitialized?: boolean, detected_stacks?: string[], fingerprint?: string, laws?: LawSummary[], gates?: GateSummary[], ratchets?: RatchetSummary[], facts?: FactSummary[], tools?: ToolSummary[], upstreams?: UpstreamSummary[], decisions?: DecisionSummary[], raw_lines?: number, error?: string }} EdictResp
 * @typedef {{ name: string, description?: string, inputSchema?: { properties?: Record<string, unknown> } }} McpTool
 * @typedef {{ op?: "toggle" | "replace" | "insert" | "delete", source?: string, line?: number, toggle?: number, raw?: string }} SaveEdit
 */

let rpcSeq = 1;

/** @returns {Promise<MetaResp>} */
export async function fetchMeta() {
  const res = await fetch("/api/meta");
  return res.json();
}

/** @returns {Promise<EdictResp>} */
export async function fetchEdict() {
  const res = await fetch("/api/edict");
  return res.json();
}

/**
 * @param {string} fingerprint
 * @param {SaveEdit[]} edits
 * @returns {Promise<{ ok: boolean, status: number, data: EdictResp }>}
 */
export async function postSave(fingerprint, edits) {
  const res = await fetch("/api/save", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Edict-CSRF": "1" },
    body: JSON.stringify({ fingerprint, edits }),
  });
  const data = await res.json();
  return { ok: res.ok, status: res.status, data };
}

/**
 * @param {string} method
 * @param {Record<string, unknown>} [params]
 */
export async function postRpc(method, params) {
  const payload = {
    jsonrpc: "2.0",
    id: rpcSeq++,
    method,
    ...(params ? { params } : {}),
  };
  const t0 = performance.now();
  const res = await fetch("/mcp", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const ms = Math.round(performance.now() - t0);
  const data = await res.json();
  return { ok: res.ok, ms, payload, data };
}
