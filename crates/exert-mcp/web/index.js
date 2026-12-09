// @ts-check

import { fetchExert, fetchMeta, postRpc, postSave } from "./js/api.js";
import { loadTemplates } from "./js/dom.js";
import { initRum } from "./js/rum.js";
import { buildShell } from "./js/shell.js";
import { bindGlobalKeys } from "./js/sim.js";
import { applyCvd, applyTheme, restoreSavedStaged, state, writeSavedStaged } from "./js/state.js";

export const exert = {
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
    /** @type {Record<string, unknown>} */
    const sample = {};
    for (const k of Object.keys(props)) {
      const t = props[k]?.type;
      sample[k] =
        t === "array" ? [] : t === "object" ? {} : t === "boolean" ? false : t === "integer" || t === "number" ? 0 : "";
    }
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
      exert.selectTool(tools.some((/** @type {{ name: string }} */ t) => t.name === cur) ? cur : tools[0].name);
    } else {
      state.selectedTool.set("");
    }
  },

  async load() {
    const [meta, data] = await Promise.all([fetchMeta(), fetchExert()]);
    state.meta.set(meta);
    state.exert.set(data);
    const { restored, dropped } = restoreSavedStaged(data);
    state.staged.set(restored);
    state.stageNote.set(dropped ? "Pruned stale draft (canon changed on disk)" : "Draft saved locally");
    await exert.syncTools(meta.mcp_http);
  },

  async saveStaged() {
    const entries = Object.values(state.staged.get());
    if (entries.length === 0 || state.saving.get()) return;
    state.saving.set(true);
    state.stageNote.set("Applying atomic write...");
    try {
      const payload = entries.map((e) => {
        if (e.op === "insert")
          return {
            op: /** @type {const} */ ("insert"),
            source: e.source,
            ...(e.insertLine ? { line: e.insertLine } : {}),
            raw: e.nextRaw || e.raw,
          };
        if (e.op === "replace")
          return {
            op: /** @type {const} */ ("replace"),
            source: e.source,
            line: e.line,
            raw: e.nextRaw || e.raw,
          };
        if (e.op === "delete")
          return {
            op: /** @type {const} */ ("delete"),
            source: e.source,
            line: e.line,
          };
        return {
          op: /** @type {const} */ ("toggle"),
          source: e.source,
          line: e.line,
          toggle: e.next ?? 0,
        };
      });
      const { ok, status, data } = await postSave(state.exert.get().fingerprint || "", payload);
      if (!ok || data.error) {
        state.stageNote.set(String(data.error || `HTTP ${status}`));
        return;
      }
      state.staged.set({});
      writeSavedStaged("", {});
      state.exert.set(data);
      const meta = await fetchMeta();
      state.meta.set(meta);
      await exert.syncTools(meta.mcp_http);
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
    state.sim.set({
      status: "running",
      latency: "",
      output: "Running tools/call...",
    });
    const { ms, data } = await postRpc("tools/call", {
      name: state.selectedTool.get(),
      arguments: args,
    });
    const isErr = Boolean(data?.error || data?.result?.isError);
    state.sim.set({
      status: isErr ? "error" : "ok",
      latency: `${ms} ms`,
      output: JSON.stringify(data, null, 2),
    });
  },

  /** @param {HTMLElement} root */
  mount(root) {
    const s = state;
    applyTheme(s.theme.get());
    s.theme.sub(applyTheme);
    applyCvd(s.cvd.get());
    s.cvd.sub(applyCvd);
    if (!exert.shortcutsReady) {
      exert.shortcutsReady = true;
      bindGlobalKeys({
        onSave: () => void exert.saveStaged(),
        onReload: () => void exert.load(),
      });
    }

    root.replaceChildren(
      buildShell({
        onSave: () => void exert.saveStaged(),
        onReload: () => void exert.load(),
        onSimSubmit: (e) => void exert.submitSim(e),
        onSelectTool: (name) => exert.selectTool(name),
      }),
    );
  },
};

const rootEl = document.getElementById("root");
if (rootEl) {
  initRum();
  loadTemplates()
    .then(() => {
      exert.mount(rootEl);
      return exert.load();
    })
    .catch((err) => console.error("[exert] bootstrap failed:", err));
}
