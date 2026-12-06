// @ts-check

import { h, signal } from "./dom.js";
import { SHORTCUT_LABEL, renderSwitch, state } from "./state.js";

/**
 * @param {string} needle
 * @param {(string | number)[]} fields
 */
function matchesQuery(needle, fields) {
  return !needle || fields.some((f) => String(f).toLowerCase().includes(needle));
}

export function focusFilter() {
  if (state.tab.get() !== "overview") state.tab.set("overview");
  const input = document.querySelector('[data-ref="filter-input"]');
  if (input instanceof HTMLInputElement) {
    input.focus();
    input.select();
  }
}

/**
 * @param {HTMLElement} current
 * @param {1 | -1} delta
 */
function stepSwitchFocus(current, delta) {
  const stop = current.closest('main [data-switch], main [data-segmented] button[role="radio"][tabindex="0"]');
  if (!(stop instanceof HTMLElement)) return false;
  /** @type {HTMLElement[]} */
  const stops = [];
  for (const el of document.querySelectorAll('main [data-switch], main [data-segmented] button[role="radio"][tabindex="0"]')) {
    if (el instanceof HTMLElement && !el.closest("[hidden]")) stops.push(el);
  }
  const next = stops[stops.indexOf(stop) + delta];
  if (next) {
    next.focus();
    next.scrollIntoView({ block: "nearest" });
  }
  return true;
}

/**
 * @param {{ onSave: () => void, onReload: () => void }} actions
 */
export function bindGlobalKeys(actions) {
  window.addEventListener("keydown", (/** @type {KeyboardEvent} */ e) => {
    const mod = e.ctrlKey || e.metaKey;
    const t = e.target;
    const inField = t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement;

    if (!mod && !e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp") && t instanceof HTMLElement) {
      if (stepSwitchFocus(t, e.key === "ArrowDown" ? 1 : -1)) {
        e.preventDefault();
        return;
      }
    }
    if ((mod && e.key.toLowerCase() === "k") || (!mod && !e.altKey && !inField && e.key === "/")) {
      e.preventDefault();
      focusFilter();
      return;
    }
    if (mod && e.key === "Enter") {
      if (state.tab.get() === "overview" && Object.keys(state.staged.get()).length > 0) {
        e.preventDefault();
        actions.onSave();
      } else if (state.tab.get() === "sim" && state.meta.get().mcp_http) {
        const form = document.querySelector('[data-ref="sim-form"]');
        if (form instanceof HTMLFormElement) {
          e.preventDefault();
          form.requestSubmit();
        }
      }
      return;
    }
    if (e.altKey && !mod) {
      const k = e.key.toLowerCase();
      if (k === "1") { e.preventDefault(); state.tab.set("overview"); }
      else if (k === "2") { e.preventDefault(); state.tab.set("sim"); }
      else if (k === "c") { e.preventDefault(); state.cvd.set(!state.cvd.get()); }
      else if (k === "r") { e.preventDefault(); actions.onReload(); }
    }
  });
}

export function buildOverview() {
  const s = state;
  const needle = signal.derived([s.query], () => s.query.get().trim().toLowerCase());
  const hasQuery = signal.derived([needle], () => needle.get().length > 0);
  const laws = signal.derived([s.edict, needle], () =>
    (s.edict.get().laws || []).filter((l) => matchesQuery(needle.get(), [l.id, l.severity, l.include, l.title, `${l.source}:${l.line}`]))
  );
  const gates = signal.derived([s.edict, needle], () =>
    (s.edict.get().gates || []).filter((g) => matchesQuery(needle.get(), ["gate", g.id, g.cmd.join(" "), `${g.source}:${g.line}`]))
  );
  const ratchets = signal.derived([s.edict, needle], () =>
    (s.edict.get().ratchets || []).filter((r) => matchesQuery(needle.get(), ["ratchet", r.kind, r.file, r.max, `${r.source}:${r.line}`]))
  );
  const tools = signal.derived([s.edict, needle], () =>
    (s.edict.get().tools || []).filter((t) => matchesQuery(needle.get(), [t.name, t.description, `${t.source}:${t.line}`]))
  );
  const decisions = signal.derived([s.edict, needle], () =>
    (s.edict.get().decisions || []).filter((d) => matchesQuery(needle.get(), [`#${d.seq}`, d.summary, d.reason, d.ts]))
  );
  const total = signal.derived([laws, gates, ratchets, tools, decisions], () =>
    laws.get().length + gates.get().length + ratchets.get().length + tools.get().length + decisions.get().length
  );

  return h("#overview", null, {
    "stat-lines": signal.derived([s.edict], () => String(s.edict.get().raw_lines || 0)),
    "stat-laws": signal.derived([s.edict], () => String((s.edict.get().laws || []).filter((l) => l.toggle !== 0).length)),
    "stat-gates": signal.derived([s.edict], () => String((s.edict.get().gates || []).filter((g) => g.toggle !== 0).length + (s.edict.get().ratchets || []).filter((r) => r.toggle !== 0).length)),
    "stat-tools": signal.derived([s.edict], () => String((s.edict.get().tools || []).filter((t) => t.toggle !== 0).length)),
    "stat-decisions": signal.derived([s.edict], () => String((s.edict.get().decisions || []).length)),
    "filter-input": {
      value: s.query,
      on: {
        input: (/** @type {Event} */ e) => { if (e.target instanceof HTMLInputElement) s.query.set(e.target.value); },
        keydown: (/** @type {KeyboardEvent} */ e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            if (s.query.get()) s.query.set("");
            else if (e.target instanceof HTMLInputElement) e.target.blur();
          }
        },
      },
    },
    "filter-count": {
      hidden: signal.derived([hasQuery], () => !hasQuery.get()),
      "data-state": signal.derived([total], () => (total.get() > 0 ? "ok" : "warn")),
      text: signal.derived([total], () => `${total.get()} ${total.get() === 1 ? "match" : "matches"}`),
    },
    "filter-kbd": {
      text: signal.derived([hasQuery], () => (hasQuery.get() ? "Esc" : SHORTCUT_LABEL)),
      on: { click: () => { if (hasQuery.get()) s.query.set(""); focusFilter(); } },
    },
    "filter-empty": { hidden: signal.derived([hasQuery, total], () => !hasQuery.get() || total.get() > 0) },
    "filter-empty-msg": signal.derived([s.query], () => `No governance rows match "${s.query.get().trim()}".`),
    "card-laws": { hidden: signal.derived([hasQuery, laws], () => hasQuery.get() && laws.get().length === 0) },
    "tbody-laws": signal.derived([laws], () => laws.get().map((l) => h("#law-row", null, { switch: renderSwitch(l, l.id), id: l.id, severity: { text: l.severity, "data-state": l.severity === "gate" ? "ok" : "warn" }, include: l.include, title: l.title, source: `${l.source}:${l.line}` }))),
    "card-gates": { hidden: signal.derived([hasQuery, gates, ratchets], () => hasQuery.get() && gates.get().length + ratchets.get().length === 0) },
    "tbody-gates": signal.derived([gates, ratchets], () => [
      ...gates.get().map((g) => h("#gate-row", null, { switch: renderSwitch(g, g.id), kind: { text: "gate", "data-state": "ok" }, id: g.id, detail: `${g.cmd.join(" ")} (${g.timeout_sec}s)`, source: `${g.source}:${g.line}` })),
      ...ratchets.get().map((r) => h("#gate-row", null, { switch: renderSwitch(r, `${r.kind}:${r.file}`), kind: { text: "ratchet", "data-state": "warn" }, id: r.kind, detail: `${r.file} <= ${r.max}`, source: `${r.source}:${r.line}` })),
    ]),
    "card-tools": { hidden: signal.derived([hasQuery, tools], () => hasQuery.get() && tools.get().length === 0) },
    "tbody-tools": signal.derived([tools], () => tools.get().map((t) => h("#tool-row", null, { switch: renderSwitch(t, t.name), name: t.name, desc: t.description, source: `${t.source}:${t.line}` }))),
    "card-decisions": { hidden: signal.derived([hasQuery, decisions], () => hasQuery.get() && decisions.get().length === 0) },
    "tbody-decisions": signal.derived([decisions], () => decisions.get().map((d) => h("#decision-row", null, { seq: String(d.seq), switch: renderSwitch(d, `decision #${d.seq}`), summary: d.summary, reason: d.reason, ts: d.ts }))),
  });
}

/** @param {(e: SubmitEvent) => void} onSubmit */
export function buildSim(onSubmit) {
  const s = state;
  return h("#sim", null, {
    "sim-disabled": { hidden: signal.derived([s.meta], () => Boolean(s.meta.get().mcp_http)) },
    "sim-latency": signal.derived([s.sim], () => s.sim.get().latency),
    "sim-form": { on: { submit: onSubmit } },
    "sim-tool": signal.derived([s.mcpTools], () => s.mcpTools.get().map((t) => h("#option", null, { opt: { text: t.name, value: t.name } }))),
    "sim-desc": signal.derived([s.mcpTools, s.selectedTool], () => s.mcpTools.get().find((t) => t.name === s.selectedTool.get())?.description || "No active tools defined."),
    "sim-args": { value: s.argsText, on: { input: (/** @type {Event} */ e) => { if (e.target instanceof HTMLTextAreaElement) s.argsText.set(e.target.value); } } },
    "sim-run": { disabled: signal.derived([s.meta, s.sim], () => !s.meta.get().mcp_http || s.sim.get().status === "running") },
    "sim-status": { text: signal.derived([s.sim], () => s.sim.get().status), "data-state": signal.derived([s.sim], () => s.sim.get().status) },
    "sim-out": signal.derived([s.sim], () => s.sim.get().output),
  });
}
