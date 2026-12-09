// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { attachSessionSpy, findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP view: Sorted :N order, cursor-following (+) edge, and positional insert persistence", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "dark" });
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

    // Switch to Sorted :N view
    await cdp.evaluate(`document.querySelector('[data-ref="view-sorted"]')?.click()`);
    await cdp.waitFor(`!document.querySelector('[data-ref="card-sorted"]')?.hidden`);
    await cdp.snap("view-sorted");

    const locs = await cdp.evaluate(
      `[...document.querySelectorAll('[data-ref="list-sorted"] [data-loc]')].map((el) => (el.textContent || '').trim())`,
    );
    assert.deepEqual(locs, [":2", ":3", ":4", ":5", ":6", ":7"], "Sorted view must list rows in file line order");

    // Hover edge between :2 and :3 (2nd edge button) and verify cursor-following --x
    const box = await cdp.evaluate(`(() => {
      const btn = document.querySelectorAll('[data-ref="list-sorted"] [data-edge]')[1];
      if (!btn) return null;
      const r = btn.getBoundingClientRect();
      return { x: Math.round(r.left + r.width * 0.35), y: Math.round(r.top + r.height / 2) };
    })()`);
    assert.ok(box, "Missing edge between :2 and :3");
    await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: box.x, y: box.y });
    await cdp.snap("edge-hover");
    const cssX = await cdp.evaluate(
      `document.querySelectorAll('[data-ref="list-sorted"] [data-edge]')[1]?.style.getPropertyValue('--x') || ''`,
    );
    assert.ok(cssX.endsWith("px"), `Expected cursor-tracked --x in px, got "${cssX}"`);

    // Click edge -> auto-infers "law" from :2 above, switch dropdown to "fact", stage positional +:3
    await cdp.send("Input.dispatchMouseEvent", {
      type: "mousePressed",
      x: box.x,
      y: box.y,
      button: "left",
      clickCount: 1,
    });
    await cdp.send("Input.dispatchMouseEvent", {
      type: "mouseReleased",
      x: box.x,
      y: box.y,
      button: "left",
      clickCount: 1,
    });
    await cdp.waitFor(`!document.querySelectorAll('[data-ref="list-sorted"] [data-edge-form]')[1]?.hidden`);

    const inferred = await cdp.evaluate(
      `document.querySelectorAll('[data-ref="list-sorted"] select[name="row_kind"]')[1]?.value`,
    );
    assert.equal(inferred, "law", "Edge below :2 (law) should infer law");

    await cdp.evaluate(`(() => {
      const sel = document.querySelectorAll('[data-ref="list-sorted"] select[name="row_kind"]')[1];
      if (sel) { sel.value = 'fact'; sel.dispatchEvent(new Event('change', { bubbles: true })); }
    })()`);
    await cdp.snap("edge-insert-open");

    await cdp.evaluate(`document.querySelectorAll('[data-ref="list-sorted"] [data-ref="edge-stage"]')[1]?.click()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('+:3')`);

    // Apply via /api/save -> verify new fact row persisted at :3
    await cdp.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => /apply/i.test(b.textContent || ''));
      btn?.click();
    })()`);
    await cdp.waitFor(`!(document.body?.textContent || '').includes('1 staged change')`);
    await cdp.snap("edge-insert-saved");

    const rowAt3 = await cdp.evaluate(`(() => {
      const rows = [...document.querySelectorAll('[data-ref="list-sorted"] [data-row]')];
      return rows[1]?.dataset.row || '';
    })()`);
    assert.equal(rowAt3, "fact", "Positional insert at :3 should place the new fact row at index 1 (:3)");

    const badNet = spy.getCalls().filter((c) => (c.status && c.status >= 400) || c.failed);
    assert.deepEqual(badNet, [], `HTTP errors: ${JSON.stringify(badNet)}`);
    assert.deepEqual(cdp.exceptions, [], `Exceptions: ${JSON.stringify(cdp.exceptions)}`);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
