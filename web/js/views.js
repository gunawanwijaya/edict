// @ts-check

import { h, signal } from "./dom.js";
import { focusFilter } from "./sim.js";
import { renderSwitch, SHORTCUT_LABEL, stageDeleteRow, state } from "./state.js";

/**
 * @param {string} needle
 * @param {(string | number)[]} fields
 */
function matchesQuery(needle, fields) {
  return !needle || fields.some((f) => String(f).toLowerCase().includes(needle));
}

/**
 * @param {import("./api.js").RowCoord} row
 */
function renderRowOps(row) {
  return h("#row-ops", null, {
    edit: {
      disabled: !row.line,
      on: {
        click: () => {
          const st = state.staged.get()[`${row.source}:${row.line}`];
          const curRaw = st?.nextRaw || row.raw;
          state.composer.set({
            open: true,
            mode: "replace",
            source: row.source,
            line: row.line,
            origRaw: row.raw,
            raw: curRaw,
          });
        },
      },
    },
    del: { disabled: !row.line, on: { click: () => stageDeleteRow(row) } },
  });
}

/** @param {import("./api.js").RowCoord} r */
const fmtSource = (r) => (r.line ? `${r.source}:${r.line}` : "preset");

export function buildOverview() {
  const s = state;
  const needle = signal.derived([s.query], () => s.query.get().trim().toLowerCase());
  const hasQuery = signal.derived([needle], () => needle.get().length > 0);
  const laws = signal.derived([s.edict, needle], () =>
    (s.edict.get().laws || []).filter((l) =>
      matchesQuery(needle.get(), [l.id, l.severity, l.include, l.title, fmtSource(l)]),
    ),
  );
  const gates = signal.derived([s.edict, needle], () =>
    (s.edict.get().gates || []).filter((g) =>
      matchesQuery(needle.get(), ["gate", g.id, g.cmd.join(" "), fmtSource(g)]),
    ),
  );
  const ratchets = signal.derived([s.edict, needle], () =>
    (s.edict.get().ratchets || []).filter((r) =>
      matchesQuery(needle.get(), ["ratchet", r.kind, r.file, r.max, fmtSource(r)]),
    ),
  );
  const tools = signal.derived([s.edict, needle], () =>
    (s.edict.get().tools || []).filter((t) => matchesQuery(needle.get(), [t.name, t.description, fmtSource(t)])),
  );
  const upstreams = signal.derived([s.edict, needle], () =>
    (s.edict.get().upstreams || []).filter((u) =>
      matchesQuery(needle.get(), [u.id, u.description, u.status?.conformance || "", fmtSource(u)]),
    ),
  );
  const decisions = signal.derived([s.edict, needle], () =>
    (s.edict.get().decisions || []).filter((d) => matchesQuery(needle.get(), [`#${d.seq}`, d.summary, d.reason, d.ts])),
  );
  const total = signal.derived(
    [laws, gates, ratchets, tools, upstreams, decisions],
    () =>
      laws.get().length +
      gates.get().length +
      ratchets.get().length +
      tools.get().length +
      upstreams.get().length +
      decisions.get().length,
  );

  return h("#overview", null, {
    "stat-lines": signal.derived([s.edict], () => String(s.edict.get().raw_lines || 0)),
    "stat-laws": signal.derived([s.edict], () =>
      String((s.edict.get().laws || []).filter((l) => l.toggle !== 0).length),
    ),
    "stat-gates": signal.derived([s.edict], () =>
      String(
        (s.edict.get().gates || []).filter((g) => g.toggle !== 0).length +
          (s.edict.get().ratchets || []).filter((r) => r.toggle !== 0).length,
      ),
    ),
    "stat-tools": signal.derived([s.edict], () =>
      String((s.edict.get().tools || []).filter((t) => t.toggle !== 0).length),
    ),
    "stat-upstreams": signal.derived([s.edict], () =>
      String((s.edict.get().upstreams || []).filter((u) => u.toggle !== 0).length),
    ),
    "filter-input": {
      value: s.query,
      on: {
        input: (/** @type {Event} */ e) => {
          if (e.target instanceof HTMLInputElement) s.query.set(e.target.value);
        },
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
      on: {
        click: () => {
          if (hasQuery.get()) s.query.set("");
          focusFilter();
        },
      },
    },
    "filter-empty": {
      hidden: signal.derived([hasQuery, total], () => !hasQuery.get() || total.get() > 0),
    },
    "filter-empty-msg": signal.derived([s.query], () => `No governance rows match "${s.query.get().trim()}".`),
    "card-laws": {
      hidden: signal.derived([hasQuery, laws], () => hasQuery.get() && laws.get().length === 0),
    },
    "tbody-laws": signal.derived([laws], () =>
      laws.get().map((l) =>
        h("#law-row", null, {
          switch: renderSwitch(l, l.id),
          id: l.id,
          severity: {
            text: l.severity,
            "data-state": l.severity === "gate" ? "ok" : "warn",
          },
          include: l.include,
          title: l.title,
          source: fmtSource(l),
          ops: renderRowOps(l),
        }),
      ),
    ),
    "card-gates": {
      hidden: signal.derived(
        [hasQuery, gates, ratchets],
        () => hasQuery.get() && gates.get().length + ratchets.get().length === 0,
      ),
    },
    "tbody-gates": signal.derived([gates, ratchets], () => [
      ...gates.get().map((g) =>
        h("#gate-row", null, {
          switch: renderSwitch(g, g.id),
          kind: { text: "gate", "data-state": "ok" },
          id: g.id,
          detail: `${g.cmd.join(" ")} (${g.timeout_sec}s)`,
          source: fmtSource(g),
          ops: renderRowOps(g),
        }),
      ),
      ...ratchets.get().map((r) =>
        h("#gate-row", null, {
          switch: renderSwitch(r, `${r.kind}:${r.file}`),
          kind: { text: "ratchet", "data-state": "warn" },
          id: r.kind,
          detail: `${r.file} <= ${r.max}`,
          source: fmtSource(r),
          ops: renderRowOps(r),
        }),
      ),
    ]),
    "card-tools": {
      hidden: signal.derived([hasQuery, tools], () => hasQuery.get() && tools.get().length === 0),
    },
    "tbody-tools": signal.derived([tools], () =>
      tools.get().map((t) =>
        h("#tool-row", null, {
          switch: renderSwitch(t, t.name),
          name: t.name,
          desc: t.description,
          source: fmtSource(t),
          ops: renderRowOps(t),
        }),
      ),
    ),
    "card-upstreams": {
      hidden: signal.derived([upstreams], () => upstreams.get().length === 0),
    },
    "tbody-upstreams": signal.derived([upstreams], () =>
      upstreams.get().map((u) => {
        const tier = u.status?.conformance || "unknown";
        const pv = u.status?.protocol_version ? ` (${u.status.protocol_version})` : "";
        const st =
          u.status?.state === "error"
            ? "error"
            : tier === "modern" || tier === "current"
              ? "ok"
              : tier === "legacy"
                ? "warn"
                : "idle";
        return h("#upstream-row", null, {
          switch: renderSwitch(u, u.id),
          id: u.id,
          conf: {
            text: `${u.status?.state || "idle"} · ${tier}${pv}`,
            "data-state": st,
          },
          allow: u.allow.join(", "),
          source: fmtSource(u),
          ops: renderRowOps(u),
        });
      }),
    ),
    "card-decisions": {
      hidden: signal.derived([decisions], () => decisions.get().length === 0),
    },
    "tbody-decisions": signal.derived([decisions], () =>
      decisions.get().map((d) =>
        h("#decision-row", null, {
          seq: String(d.seq),
          switch: renderSwitch(d, `decision #${d.seq}`),
          summary: d.summary,
          reason: d.reason,
          ts: d.ts,
          ops: renderRowOps(d),
        }),
      ),
    ),
  });
}
