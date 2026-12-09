// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP filter: Ctrl+K focuses search, filters rows live, shows empty state, Esc clears", async (t) => {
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

    // Ctrl+K (modifier bit 2 = Control)
    await cdp.pressKey("k", 2);
    const focused = await cdp.evaluate(`document.activeElement?.tagName === 'INPUT'`);
    assert.equal(focused, true, "Ctrl+K did not focus filter input");

    await cdp.send("Input.insertText", { text: "sec/no-eval" });
    await cdp.waitFor(`(document.body?.textContent || '').includes('1 match')`);
    await cdp.snap("filter-match");

    await cdp.evaluate(`(() => {
      const inp = document.activeElement;
      if (inp && 'value' in inp) { inp.value = 'zzz-no-match'; inp.dispatchEvent(new Event('input', { bubbles: true })); }
    })()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('0 match')`);
    await cdp.snap("filter-empty");

    await cdp.pressKey("Escape");
    await cdp.waitFor(`(document.body?.textContent || '').includes('6 match')`);
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
