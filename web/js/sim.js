// @ts-check

import { h, signal } from "./dom.js";
import { state } from "./state.js";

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
  const stop = current.closest('main [data-switch], main [data-segmented] button[tabindex="0"]');
  if (!(stop instanceof HTMLElement)) return false;
  /** @type {HTMLElement[]} */
  const stops = [];
  for (const el of document.querySelectorAll('main [data-switch], main [data-segmented] button[tabindex="0"]')) {
    if (el instanceof HTMLElement && !el.closest("[hidden]")) stops.push(el);
  }
  const next = stops[stops.indexOf(stop) + delta];
  if (next) {
    next.focus();
    next.scrollIntoView({ block: "nearest" });
  }
  return true;
}

/** @param {{ onSave: () => void, onReload: () => void }} actions */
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
      if (k === "1") {
        e.preventDefault();
        state.tab.set("overview");
      } else if (k === "2") {
        e.preventDefault();
        state.tab.set("sim");
      } else if (k === "c") {
        e.preventDefault();
        state.cvd.set(!state.cvd.get());
      } else if (k === "r") {
        e.preventDefault();
        actions.onReload();
      }
    }
  });
}

/** @param {(e: SubmitEvent) => void} onSubmit */
export function buildSim(onSubmit) {
  const s = state;
  return h("#sim", null, {
    "sim-disabled": {
      hidden: signal.derived([s.meta], () => Boolean(s.meta.get().mcp_http)),
    },
    "sim-latency": signal.derived([s.sim], () => s.sim.get().latency),
    "sim-form": { on: { submit: onSubmit } },
    "sim-tool": signal.derived([s.mcpTools], () =>
      s.mcpTools.get().map((t) => h("#option", null, { opt: { text: t.name, value: t.name } })),
    ),
    "sim-desc": signal.derived(
      [s.mcpTools, s.selectedTool],
      () => s.mcpTools.get().find((t) => t.name === s.selectedTool.get())?.description || "No active tools defined.",
    ),
    "sim-args": {
      value: s.argsText,
      on: {
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLTextAreaElement) s.argsText.set(e.target.value);
        },
      },
    },
    "sim-run": {
      disabled: signal.derived([s.meta, s.sim], () => !s.meta.get().mcp_http || s.sim.get().status === "running"),
    },
    "sim-status": {
      text: signal.derived([s.sim], () => s.sim.get().status),
      "data-state": signal.derived([s.sim], () => s.sim.get().status),
    },
    "sim-out": signal.derived([s.sim], () => s.sim.get().output),
  });
}
