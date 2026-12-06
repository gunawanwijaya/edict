// @ts-check

import { fetchEdict, fetchMeta, postRpc, postSave } from "./js/api.js";
import { renderDiffHunk } from "./js/diff.js";
import { h, loadTemplates, signal } from "./js/dom.js";
import { initRum } from "./js/rum.js";
import { THEME_ORDER, applyCvd, applyTheme, discardStaged, restoreSavedStaged, state, writeSavedStaged } from "./js/state.js";
import { bindGlobalKeys, buildOverview, buildSim } from "./js/views.js";

export { h, signal };

export const edict = {
  shortcutsReady: false,
  state,

  /** @param {string} name */
  selectTool(name) {
    state.selectedTool.set(name);
    const props = state.mcpTools.get().find((t) => t.name === name)?.inputSchema?.properties;
    if (!props) {
      state.argsText.set("{}");
      return;
    }
    /** @type {Record<string, string>} */
    const sample = {};
    for (const k of Object.keys(props)) sample[k] = "";
    state.argsText.set(JSON.stringify(sample, null, 2));
  },

  /** @param {boolean} mcpHttp */
  async syncTools(mcpHttp) {
    if (!mcpHttp) return;
    const { data } = await postRpc("tools/list");
    const tools = data?.result?.tools || [];
    state.mcpTools.set(tools);
    if (tools.length > 0) {
      const cur = state.selectedTool.get();
      edict.selectTool(tools.some((/** @type {{ name: string }} */ t) => t.name === cur) ? cur : tools[0].name);
    } else {
      state.selectedTool.set("");
    }
  },

  async load() {
    const [meta, data] = await Promise.all([fetchMeta(), fetchEdict()]);
    state.meta.set(meta);
    state.edict.set(data);
    const { restored, dropped } = restoreSavedStaged(data);
    state.staged.set(restored);
    state.stageNote.set(dropped ? "Pruned stale draft (.edict/ changed on disk)" : "Draft saved locally");
    await edict.syncTools(meta.mcp_http);
  },

  async saveStaged() {
    const entries = Object.values(state.staged.get());
    if (entries.length === 0 || state.saving.get()) return;
    state.saving.set(true);
    state.stageNote.set("Applying atomic write...");
    try {
      const { ok, status, data } = await postSave(
        state.edict.get().fingerprint || "",
        entries.map((e) => ({ source: e.source, line: e.line, toggle: e.next }))
      );
      if (!ok || data.error) {
        state.stageNote.set(String(data.error || `HTTP ${status}`));
        return;
      }
      state.staged.set({});
      writeSavedStaged("", {});
      state.edict.set(data);
      const meta = await fetchMeta();
      state.meta.set(meta);
      await edict.syncTools(meta.mcp_http);
    } catch (err) {
      state.stageNote.set(`Save failed: ${err}`);
    } finally {
      state.saving.set(false);
    }
  },

  /** @param {SubmitEvent} e */
  async submitSim(e) {
    e.preventDefault();
    /** @type {Record<string, unknown>} */
    let args;
    try {
      args = JSON.parse(state.argsText.get() || "{}");
    } catch (err) {
      state.sim.set({ status: "error", latency: "", output: String(err) });
      return;
    }
    state.sim.set({ status: "running", latency: "", output: "Running tools/call..." });
    const { ms, payload, data } = await postRpc("tools/call", {
      name: state.selectedTool.get(),
      arguments: args,
    });
    const isErr = Boolean(data?.error || data?.result?.isError);
    state.sim.set({
      status: isErr ? "error" : "ok",
      latency: `${ms} ms`,
      output: JSON.stringify({ request: payload, response: data }, null, 2),
    });
  },

  /** @param {HTMLElement} root */
  mount(root) {
    const s = state;
    applyTheme(s.theme.get());
    s.theme.sub(applyTheme);
    applyCvd(s.cvd.get());
    s.cvd.sub(applyCvd);
    if (!edict.shortcutsReady) {
      edict.shortcutsReady = true;
      bindGlobalKeys({ onSave: () => void edict.saveStaged(), onReload: () => void edict.load() });
    }

    const stagedList = signal.derived([s.staged], () =>
      Object.values(s.staged.get()).sort((a, b) => a.source.localeCompare(b.source) || a.line - b.line)
    );
    const isLight = signal.derived([s.theme], () => s.theme.get() === "light");
    const isAuto = signal.derived([s.theme], () => s.theme.get() === "auto");
    const isDark = signal.derived([s.theme], () => s.theme.get() === "dark");
    const isOverview = signal.derived([s.tab], () => s.tab.get() === "overview");
    const isSim = signal.derived([s.tab], () => s.tab.get() === "sim");

    root.replaceChildren(
      h("#shell", null, {
        project: signal.derived([s.meta], () => s.meta.get().project || ""),
        vcs: signal.derived([s.meta], () => `vcs: ${s.meta.get().vcs}`),
        dirty: { hidden: signal.derived([s.meta], () => !s.meta.get().dirty), "data-state": "warn", text: ".edict modified" },
        mode: { text: signal.derived([s.meta], () => `mcp: ${s.meta.get().mode}`), "data-state": signal.derived([s.meta], () => (s.meta.get().mcp_http ? "ok" : "off")) },
        "cvd-toggle": { "aria-pressed": s.cvd, "data-active": s.cvd, on: { click: () => s.cvd.set(!s.cvd.get()) } },
        "theme-group": {
          on: {
            keydown: (/** @type {KeyboardEvent} */ e) => {
              if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
              e.preventDefault();
              const nextMode = THEME_ORDER[(THEME_ORDER.indexOf(s.theme.get()) + (e.key === "ArrowRight" ? 1 : 2)) % 3];
              s.theme.set(nextMode);
              const btn = document.querySelector(`[data-ref="theme-${nextMode}"]`);
              if (btn instanceof HTMLElement) btn.focus();
            },
          },
        },
        "theme-light": { "aria-checked": isLight, "data-active": isLight, tabindex: signal.derived([isLight], () => (isLight.get() ? 0 : -1)), on: { click: () => s.theme.set("light") } },
        "theme-auto": { "aria-checked": isAuto, "data-active": isAuto, tabindex: signal.derived([isAuto], () => (isAuto.get() ? 0 : -1)), on: { click: () => s.theme.set("auto") } },
        "theme-dark": { "aria-checked": isDark, "data-active": isDark, tabindex: signal.derived([isDark], () => (isDark.get() ? 0 : -1)), on: { click: () => s.theme.set("dark") } },
        reload: { on: { click: () => void edict.load() } },
        tablist: {
          on: {
            keydown: (/** @type {KeyboardEvent} */ e) => {
              if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
              e.preventDefault();
              const next = s.tab.get() === "overview" ? "sim" : "overview";
              s.tab.set(next);
              const btn = document.querySelector(`[data-ref="tab-${next}"]`);
              if (btn instanceof HTMLElement) btn.focus();
            },
          },
        },
        "tab-overview": { "aria-selected": isOverview, "data-active": isOverview, tabindex: signal.derived([isOverview], () => (isOverview.get() ? 0 : -1)), on: { click: () => s.tab.set("overview") } },
        "tab-sim": { "aria-selected": isSim, "data-active": isSim, tabindex: signal.derived([isSim], () => (isSim.get() ? 0 : -1)), on: { click: () => s.tab.set("sim") } },
        "stage-bar": { hidden: signal.derived([stagedList], () => stagedList.get().length === 0) },
        "stage-count": signal.derived([stagedList], () => {
          const n = stagedList.get().length;
          return `${n} staged ${n === 1 ? "change" : "changes"}`;
        }),
        "stage-msg": s.stageNote,
        "stage-discard": { disabled: s.saving, on: { click: discardStaged } },
        "stage-save": { disabled: s.saving, on: { click: () => void edict.saveStaged() } },
        "stage-diff": signal.derived([stagedList], () => {
          const list = stagedList.get();
          const multi = new Set(list.map((e) => e.source)).size > 1;
          return list.map((e) => renderDiffHunk(e, multi));
        }),
        overview: buildOverview(),
        sim: buildSim((e) => void edict.submitSim(e)),
        "panel-overview": { hidden: isSim },
        "panel-sim": { hidden: isOverview },
      })
    );

    h('[data-ref="sim-tool"]', {
      value: s.selectedTool,
      on: { change: (/** @type {Event} */ e) => { if (e.target instanceof HTMLSelectElement) edict.selectTool(e.target.value); } },
    });
  },
};

const rootEl = document.getElementById("root");
if (rootEl) {
  initRum()
  loadTemplates()
    .then(() => { edict.mount(rootEl); return edict.load(); })
    .catch((err) => console.error("[edict] bootstrap failed:", err));
}
