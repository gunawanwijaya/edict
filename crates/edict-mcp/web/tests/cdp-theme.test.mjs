// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP theme: light/dark switcher and CVD palette update computed styles", async (t) => {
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

    const lightBg = await cdp.evaluate(`getComputedStyle(document.body).backgroundColor`);
    await cdp.snap("theme-light");

    const switchedDark = await cdp.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button, input[type="radio"], [role="radio"]')]
        .find((el) => /dark/i.test(el.value || el.ariaLabel || el.title || el.dataset?.theme || ''));
      if (!btn) return false;
      btn.click();
      return true;
    })()`);
    assert.equal(switchedDark, true, "Dark theme control not found");
    await cdp.waitFor(`getComputedStyle(document.body).backgroundColor !== ${JSON.stringify(lightBg)}`);
    const darkBg = await cdp.evaluate(`getComputedStyle(document.body).backgroundColor`);
    assert.notEqual(darkBg, lightBg, "Body background did not change in dark mode");
    await cdp.snap("theme-dark");

    const toggledCvd = await cdp.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => /cvd/i.test(b.textContent || ''));
      if (!btn) return false;
      btn.click();
      return btn.ariaPressed === 'true' || Boolean(document.documentElement.dataset.cvd);
    })()`);
    assert.equal(toggledCvd, true, "CVD toggle did not activate");
    await cdp.snap("theme-cvd");
    assert.deepEqual(cdp.exceptions, []);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
