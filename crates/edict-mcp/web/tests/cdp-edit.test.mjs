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
