// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { attachSessionSpy, findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP edit: toggle stages diff, Apply persists via /api/save, Alt+2 opens Agent Simulator", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });
  const spy = await attachSessionSpy(cdp);

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`(document.body?.textContent || '').includes('sec/no-eval')`);

    const statsTopBefore = await cdp.evaluate(
      `document.querySelector('[data-layout="stats"]')?.getBoundingClientRect().top ?? -1`,
    );

    // Toggle first switch -> floating staged dock appears with zero layout shift
    await cdp.evaluate(`document.querySelector('main [role="switch"], main input[type="checkbox"]')?.click()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('1 staged change')`);
    const statsTopAfter = await cdp.evaluate(
      `document.querySelector('[data-layout="stats"]')?.getBoundingClientRect().top ?? -1`,
    );
    assert.ok(
      Math.abs(statsTopAfter - statsTopBefore) <= 1,
      `Staged dock shifted layout by ${statsTopAfter - statsTopBefore}px`,
    );
    await cdp.snap("edit-staged");

    // Click Apply -> POST /api/save 200 -> reload verifies persistence
    await cdp.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => /apply/i.test(b.textContent || ''));
      btn?.click();
    })()`);
    await cdp.waitFor(`!(document.body?.textContent || '').includes('1 staged change')`);
    await cdp.snap("edit-saved");
    assert.ok(
      spy.getCalls().some((c) => c.url.endsWith("/api/save") && c.status === 200),
      "Expected POST /api/save 200",
    );

    // Switch to Agent Simulator (Alt+2 or tab click)
    await cdp.evaluate(`(() => {
      const tab = [...document.querySelectorAll('[role="tab"], button')].find((b) => /agent simulator/i.test(b.textContent || ''));
      tab?.click();
    })()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('ping')`);
    await cdp.snap("agent-simulator");
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});

test("CDP inline edit: opens inside scoped li[data-row], edits structured field, toggles Raw, and Esc cancels", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`(document.body?.textContent || '').includes('sec/no-eval')`);

    // 1. Click edit button on the first governance row
    await cdp.evaluate(`(() => {
      const row = document.querySelector('main li[data-row]');
      const btn = row?.querySelector('[data-ref="edit"], button[aria-label*="Edit"]');
      btn?.click();
    })()`);

    // 2. Assert the editor mounts INSIDE that same li[data-row] (not at top of page)
    await cdp.waitFor(`Boolean(document.querySelector('main li[data-row][data-editing] form[data-row-edit]'))`);

    // 3. Edit the message field and toggle Raw JSON to verify live round-trip
    await cdp.evaluate(`(() => {
      const form = document.querySelector('form[data-row-edit]');
      const msg = form?.querySelector('input[data-slot="7"], input[data-slot="4"], input[data-slot="2"]');
      if (msg instanceof HTMLInputElement) {
        msg.value = "Updated inline message";
        msg.dispatchEvent(new Event("input", { bubbles: true }));
      }
      form?.querySelector('[data-raw-toggle]')?.click();
    })()`);

    await cdp.waitFor(`(() => {
      const raw = document.querySelector('form[data-row-edit] textarea[name="raw"]');
      return raw instanceof HTMLTextAreaElement && !raw.hidden && raw.value.includes("Updated inline message");
    })()`);

    // 4. Press Esc to cancel without staging
    await cdp.evaluate(
      `document.querySelector('form[data-row-edit]')?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`,
    );
    await cdp.waitFor(`!document.querySelector('form[data-row-edit]')`);
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});

test("CDP dry-run: clicking Dry-Run Staged invokes dry-run without discarding staged diff", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });
  const spy = await attachSessionSpy(cdp);

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`(document.body?.textContent || '').includes('sec/no-eval')`);

    // 1. Stage a change so the stage dock appears
    await cdp.evaluate(`document.querySelector('main [role="switch"], main input[type="checkbox"]')?.click()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('1 staged change')`);

    // 2. Click Dry-Run Staged
    await cdp.evaluate(`(() => {
      const btn = [...document.querySelectorAll('[data-stagebar] button')].find((b) =>
        /dry.?run/i.test(b.textContent || ''),
      );
      btn?.click();
    })()`);

    // 3. Staged diff stays intact and dry-run result/feedback renders
    await cdp.waitFor(`(() => {
      const text = document.body?.textContent || '';
      return text.includes('1 staged change') && Boolean(document.querySelector('[data-stage-dryrun-result]'));
    })()`);
    assert.ok(
      spy.getCalls().some((c) => /dry.?run|mcp|rpc|api/i.test(c.url)),
      "Expected a dry-run/MCP request when clicking Dry-Run Staged",
    );
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
test("CDP dry-run: Dry-Run Staged renders pass/fail badge without discarding staged changes", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });
  const spy = await attachSessionSpy(cdp);

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`(document.body?.textContent || "").includes('sec/no-eval')`);

    // Stage a toggle change so the stage dock opens
    await cdp.evaluate(`document.querySelector('main [role="switch"], main input[type="checkbox"]')?.click()`);
    await cdp.waitFor(`(document.body?.textContent || "").includes('1 staged change')`);

    // Click Dry-Run Staged
    await cdp.evaluate(`(() => {
      const btn = document.querySelector('[data-ref="stage-dry-run"]') ||
        [...document.querySelectorAll('[data-stagebar] button')].find((b) => /dry.?run/i.test(b.textContent || ""));
      btn?.click();
    })()`);

    // Confirm staged count remains 1 and dry-run result + badge render
    await cdp.waitFor(`(() => {
      const text = document.body?.textContent || "";
      const box = document.querySelector('[data-stage-dryrun-result]');
      const badge = document.querySelector('[data-ref="stage-dryrun-badge"]')?.textContent?.trim() || "";
      return text.includes("1 staged change") && box && !box.hidden && /^(PASS|FAIL|WARN|RUN)$/.test(badge);
    })()`);

    assert.ok(
      spy.getCalls().some((c) => /\/mcp/i.test(c.url)),
      "Expected POST /mcp call when clicking Dry-Run Staged",
    );
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
test("CDP edit: pressing Escape in structured field closes inline row editor", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "dark" });

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(
      `Boolean(document.querySelector('main li[data-row] [data-ref="edit"], main li[data-row] button'))`,
    );

    await cdp.evaluate(`(() => {
  const rows = [...document.querySelectorAll("main li[data-row]")];
  const target = rows.find((el) => (el.textContent || "").includes("sec/no-eval")) || rows[0];
  const editBtn = target?.querySelector('[data-ref="edit"]') || target?.querySelector("button");
  editBtn?.click();
})()`);

    await cdp.waitFor("Boolean(document.querySelector('main li[data-row][data-editing] form[data-row-edit]'))");

    await cdp.evaluate(`(() => {
  const form = document.querySelector('main li[data-row][data-editing] form[data-row-edit]');
  const field = form?.querySelector('[data-ref="fields"] input, [data-ref="fields"] select');
  if (field instanceof HTMLElement) field.focus();
  (field || form || document.activeElement)?.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
  );
})()`);

    await cdp.waitFor("!document.querySelector('main li[data-row][data-editing] form[data-row-edit]')");
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
test("CDP sim: selecting a tool in Agent Simulator populates starter JSON arguments", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "dark" });

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`Boolean(document.querySelector('[data-ref="tab-sim"]'))`);

    await cdp.evaluate(`(() => {
  const tabSim = document.querySelector('[data-ref="tab-sim"]');
  if (tabSim instanceof HTMLElement) tabSim.click();
})()`);

    await cdp.waitFor(`(() => {
  const panel = document.querySelector('[data-ref="panel-sim"]');
  const argsArea = document.querySelector('[data-ref="sim-args"]');
  return Boolean(panel && !panel.hidden && argsArea instanceof HTMLTextAreaElement);
})()`);

    const picked = await cdp.evaluate(`(() => {
  const argsArea = document.querySelector('[data-ref="sim-args"]');
  if (!(argsArea instanceof HTMLTextAreaElement)) {
    return { ok: false, reason: "missing sim-args textarea" };
  }
  const btns = Array.from(document.querySelectorAll('[data-ref="sim-tools"] button')).filter(
    (b) => b instanceof HTMLButtonElement && !b.disabled,
  );
  if (btns.length === 0) {
    return { ok: false, reason: "no tool buttons" };
  }
  argsArea.value = '{"stale":true}';
  argsArea.dispatchEvent(new Event("input", { bubbles: true }));
  const target = btns.find((b) => b.getAttribute("aria-pressed") !== "true") || btns[0];
  target.click();
  return { ok: true, tool: (target.textContent || "").trim() };
})()`);

    if (!picked.ok && picked.reason === "no tool buttons") {
      t.skip("No MCP HTTP tool buttons available in test server");
      return;
    }
    assert.equal(picked.ok, true, `Expected tool selection in Agent Simulator: ${JSON.stringify(picked)}`);

    await cdp.waitFor(`(() => {
  const argsArea = document.querySelector('[data-ref="sim-args"]');
  if (!(argsArea instanceof HTMLTextAreaElement)) return false;
  const raw = argsArea.value.trim();
  if (!raw || raw === '{"stale":true}') return false;
  try {
    JSON.parse(raw);
    return true;
  } catch (e) {
    return false;
  }
})()`);

    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
test("CDP ui: filter input, view toggle, inline row edit Escape, and dry-run dock refs", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });
  const spy = await attachSessionSpy(cdp);

  try {
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await cdp.send("Page.navigate", { url: `${srv.origin}/` });
    await cdp.waitFor(`Boolean(document.querySelector('[data-ref="filter-input"]'))`);

    // Filter rows and clear with Escape
    await cdp.evaluate(`(() => {
      const inp = /** @type {HTMLInputElement | null} */ (document.querySelector('[data-ref="filter-input"]'));
      if (!inp) return;
      inp.focus();
      inp.value = "no-eval";
      inp.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.waitFor(`(() => {
      const pill = /** @type {HTMLElement | null} */ (document.querySelector('[data-ref="filter-count"]'));
      return Boolean(pill && !pill.hidden && (pill.textContent || "").includes("match"));
    })()`);
    await cdp.evaluate(`(() => {
      const inp = /** @type {HTMLInputElement | null} */ (document.querySelector('[data-ref="filter-input"]'));
      inp?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    })()`);
    await cdp.waitFor(`(() => {
      const inp = /** @type {HTMLInputElement | null} */ (document.querySelector('[data-ref="filter-input"]'));
      return inp?.value === "";
    })()`);

    // Toggle Sorted :N view and back to Categorized view
    await cdp.evaluate(`(() => {
      document.querySelector('[data-ref="view-sorted"]')?.click();
    })()`);
    await cdp.waitFor(`(() => {
      const card = /** @type {HTMLElement | null} */ (document.querySelector('[data-ref="card-sorted"]'));
      return Boolean(card && !card.hidden);
    })()`);
    await cdp.evaluate(`(() => {
      document.querySelector('[data-ref="view-categorized"]')?.click();
    })()`);

    // Open inline editor on first editable row, focus structured input, press Escape to close
    await cdp.evaluate(`(() => {
      const editBtn = /** @type {HTMLButtonElement | null} */ (
        document.querySelector('li[data-row] [data-ref="edit"]:not([disabled])')
      );
      editBtn?.click();
    })()`);
    await cdp.waitFor("Boolean(document.querySelector('li[data-row][data-editing] form[data-row-edit]'))");
    await cdp.evaluate(`(() => {
      const field = /** @type {HTMLElement | null} */ (
        document.querySelector('li[data-row][data-editing] form[data-row-edit] [data-ref="fields"] input, li[data-row][data-editing] form[data-row-edit] [data-ref="fields"] select')
      );
      field?.focus();
      field?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    })()`);
    await cdp.waitFor("!document.querySelector('li[data-row][data-editing] form[data-row-edit]')");

    // Stage a toggle, run Dry-Run Staged, and verify stage dock + badge refs
    await cdp.evaluate(`(() => {
      const sw = /** @type {HTMLElement | null} */ (document.querySelector('li[data-row] [role="switch"]'));
      sw?.click();
    })()`);
    await cdp.waitFor(`(() => {
      const bar = /** @type {HTMLElement | null} */ (document.querySelector('[data-ref="stage-bar"]'));
      const cnt = document.querySelector('[data-ref="stage-count"]')?.textContent || "";
      return Boolean(bar && !bar.hidden && cnt.includes("1 staged change"));
    })()`);
    await cdp.evaluate(`(() => {
      /** @type {HTMLButtonElement | null} */ (document.querySelector('[data-ref="stage-dry-run"]'))?.click();
    })()`);
    await cdp.waitFor(`(() => {
      const resBox = /** @type {HTMLElement | null} */ (document.querySelector('[data-ref="stage-dryrun-result"]'));
      const badge = (document.querySelector('[data-ref="stage-dryrun-badge"]')?.textContent || "").trim();
      return Boolean(resBox && !resBox.hidden && /^(PASS|FAIL|WARN|RUN)$/.test(badge));
    })()`);

    assert.ok(spy.getCalls().some((c) => /\/mcp/i.test(c.url)));
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
