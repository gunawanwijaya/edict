// @ts-check

import { h, signal } from "./dom.js";

/**
 * @typedef {"auto" | "dark" | "light"} ThemeMode
 * @typedef {import("./api.js").MetaResp} MetaResp
 * @typedef {import("./api.js").RowCoord} RowCoord
 * @typedef {import("./api.js").EdictResp} EdictResp
 * @typedef {import("./api.js").McpTool} McpTool
 * @typedef {import("./diff.js").StagedEdit} StagedEdit
 * @typedef {{ status: "idle" | "running" | "ok" | "error", latency: string, output: string }} SimState
 */

const THEME_KEY = "edict.theme";
const CVD_KEY = "edict.cvd";
const STAGED_KEY = "edict.staged";
/** @type {readonly ThemeMode[]} */
export const THEME_ORDER = ["light", "auto", "dark"];
export const SHORTCUT_LABEL = /Mac|iPhone|iPad/.test(navigator.userAgent || "") ? "⌘K" : "Ctrl K";

/** @returns {ThemeMode} */
function readSavedTheme() {
  try {
    const raw = localStorage.getItem(THEME_KEY);
    if (raw === "dark" || raw === "light" || raw === "auto") return raw;
  } catch { /* ignore */ }
  return "auto";
}

/** @returns {boolean} */
function readSavedCvd() {
  try {
    return localStorage.getItem(CVD_KEY) === "on";
  } catch { /* ignore */ }
  return false;
}

/**
 * Persist staged map + disk fingerprint in localStorage.
 * @param {string} fingerprint
 * @param {Record<string, StagedEdit>} edits
 */
export function writeSavedStaged(fingerprint, edits) {
  try {
    if (Object.keys(edits).length === 0) localStorage.removeItem(STAGED_KEY);
    else localStorage.setItem(STAGED_KEY, JSON.stringify({ fingerprint, edits }));
  } catch { /* ignore */ }
}

/**
 * Rehydrate saved staged edits against live EdictResp rows; prune stale lines safely.
 * @param {EdictResp} data
 * @returns {{ restored: Record<string, StagedEdit>, dropped: boolean }}
 */
export function restoreSavedStaged(data) {
  try {
    const raw = localStorage.getItem(STAGED_KEY);
    if (!raw) return { restored: {}, dropped: false };
    const parsed = JSON.parse(raw);
    const savedEdits = parsed?.edits && typeof parsed.edits === "object" ? parsed.edits : {};
    /** @type {Record<string, RowCoord>} */
    const live = {};
    for (const r of [
      ...(data.laws || []),
      ...(data.gates || []),
      ...(data.ratchets || []),
      ...(data.tools || []),
      ...(data.decisions || []),
    ]) {
      live[`${r.source}:${r.line}`] = r;
    }
    /** @type {Record<string, StagedEdit>} */
    const restored = {};
    let dropped = false;
    for (const [k, e] of Object.entries(savedEdits)) {
      const row = live[k];
      if (!row || (parsed.fingerprint !== data.fingerprint && row.raw !== e.raw)) {
        dropped = true;
        continue;
      }
      const orig = row.toggle !== 0 ? 1 : 0;
      if (e.next !== orig) {
        restored[k] = { source: row.source, line: row.line, orig, next: e.next, raw: row.raw };
      }
    }
    writeSavedStaged(data.fingerprint || "", restored);
    return { restored, dropped };
  } catch {
    return { restored: {}, dropped: false };
  }
}

export const state = {
  theme: signal(readSavedTheme()),
  cvd: signal(readSavedCvd()),
  tab: signal(/** @type {"overview" | "sim"} */ ("overview")),
  query: signal(""),
  meta: signal(/** @type {MetaResp} */ ({ project: "", mode: "...", mcp_http: false, vcs: "...", dirty: false })),
  edict: signal(/** @type {EdictResp} */ ({ schema: "", laws: [], gates: [], ratchets: [], tools: [], decisions: [], raw_lines: 0 })),
  staged: signal(/** @type {Record<string, StagedEdit>} */ ({})),
  saving: signal(false),
  stageNote: signal("Draft saved locally"),
  mcpTools: signal(/** @type {McpTool[]} */ ([])),
  selectedTool: signal(""),
  argsText: signal("{}"),
  sim: signal(/** @type {SimState} */ ({
    status: "idle",
    latency: "",
    output: "Select a tool and run tools/call to inspect the live JSON-RPC response.",
  })),
};

/** @param {ThemeMode} mode */
export function applyTheme(mode) {
  if (mode === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = mode;
  try { localStorage.setItem(THEME_KEY, mode); } catch { /* ignore */ }
}

/** @param {boolean} enabled */
export function applyCvd(enabled) {
  if (enabled) document.documentElement.dataset.cvd = "on";
  else delete document.documentElement.dataset.cvd;
  try { localStorage.setItem(CVD_KEY, enabled ? "on" : "off"); } catch { /* ignore */ }
}

/** @param {RowCoord} row @param {number} next */
export function stageRow(row, next) {
  if (!row.line) return;
  const key = `${row.source}:${row.line}`;
  const cur = { ...state.staged.get() };
  const orig = row.toggle !== 0 ? 1 : 0;
  if (next === orig) delete cur[key];
  else cur[key] = { source: row.source, line: row.line, orig, next, raw: row.raw };
  state.stageNote.set("Draft saved locally");
  state.staged.set(cur);
  writeSavedStaged(state.edict.get().fingerprint || "", cur);
}

export function discardStaged() {
  state.staged.set({});
  writeSavedStaged("", {});
  state.stageNote.set("Draft saved locally");
}

/**
 * @param {RowCoord} row
 * @param {string} label
 * @param {readonly number[]} [states]
 */
export function renderSwitch(row, label, states = [0, 1]) {
  const key = `${row.source}:${row.line}`;
  const eff = signal.derived([state.staged], () => {
    const st = state.staged.get()[key];
    return st ? st.next : row.toggle !== 0 ? 1 : 0;
  });
  const isStaged = signal.derived([state.staged], () => Boolean(state.staged.get()[key]));

  if (states.length === 2) {
    const isOn = signal.derived([eff], () => eff.get() === states[1]);
    return h("#io-switch", {
      "aria-label": `Toggle ${label}`,
      "aria-checked": isOn,
      "data-active": isOn,
      "data-staged": isStaged,
      on: { click: () => stageRow(row, eff.get() === states[1] ? states[0] : states[1]) },
    });
  }

  return h("#multi-switch", null, {
    group: {
      "aria-label": `Select state for ${label}`,
      "data-staged": isStaged,
      children: states.map((val) => {
        const active = signal.derived([eff], () => eff.get() === val);
        return h("#multi-seg", null, {
          seg: {
            text: String(val),
            "aria-checked": active,
            "data-active": active,
            tabindex: signal.derived([active], () => (active.get() ? 0 : -1)),
            on: { click: () => stageRow(row, val) },
          },
        });
      }),
    },
  });
}
