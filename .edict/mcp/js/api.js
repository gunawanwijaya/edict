// @ts-check

/**
 * @typedef {{ project?: string, mode: string, mcp_http: boolean, vcs: string, dirty?: boolean }} MetaResp
 * @typedef {{ source: string, line: number, toggle: number, raw: string }} RowCoord
 * @typedef {RowCoord & { id: string, severity: string, include: string, title: string, remediation: string }} LawSummary
 * @typedef {RowCoord & { id: string, cmd: string[], timeout_sec: number }} GateSummary
 * @typedef {RowCoord & { kind: string, file: string, max: number }} RatchetSummary
 * @typedef {RowCoord & { name: string, description: string, cmd: string[] }} ToolSummary
 * @typedef {RowCoord & { seq: number, summary: string, reason: string, tradeoffs: string, ts: string }} DecisionSummary
 * @typedef {{ schema?: string, fingerprint?: string, laws?: LawSummary[], gates?: GateSummary[], ratchets?: RatchetSummary[], tools?: ToolSummary[], decisions?: DecisionSummary[], raw_lines?: number, error?: string }} EdictResp
 * @typedef {{ name: string, description?: string, inputSchema?: { properties?: Record<string, unknown> } }} McpTool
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
 * Persist staged toggle edits with X-Edict-CSRF header protection.
 * @param {string} fingerprint
 * @param {{ source: string, line: number, toggle: number }[]} edits
 * @returns {Promise<{ ok: boolean, status: number, data: EdictResp }>}
 */
export async function postSave(fingerprint, edits) {
  const res = await fetch("/api/save", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Edict-CSRF": "1",
    },
    body: JSON.stringify({ fingerprint, edits }),
  });
  const data = await res.json();
  return { ok: res.ok, status: res.status, data };
}

/**
 * Execute JSON-RPC 2.0 request against POST /mcp.
 * @param {string} method
 * @param {Record<string, unknown>} [params]
 */
export async function postRpc(method, params) {
  const payload = { jsonrpc: "2.0", id: rpcSeq++, method, ...(params ? { params } : {}) };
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
