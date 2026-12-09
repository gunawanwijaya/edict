// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { attachSessionSpy, auditViewport, findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP layout: desktop & mobile responsive, zero leaked [hidden], zero flex overlaps", async (t) => {
  if (!findChromeBin() && process.env.STRICT_BROWSER !== "1") {
    t.skip("No Chrome/Chromium binary found");
    return;
  }
  const srv = await startWorkbenchServer();
  const cdp = await launchCdpSession({ colorScheme: "light" });
  const spy = await attachSessionSpy(cdp);

  try {
    for (const [slug, width, height, mobile] of [
      ["layout-desktop", 1280, 800, false],
      ["layout-mobile", 390, 844, true],
    ]) {
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width,
        height,
        deviceScaleFactor: mobile ? 2 : 1,
        mobile,
      });
      await cdp.send("Page.navigate", { url: `${srv.origin}/` });
      await cdp.waitFor(`(document.body?.textContent || '').includes('sec/no-eval')`);
      await cdp.snap(String(slug));

      const audit = await auditViewport(cdp);
      assert.ok(audit.overflowX <= 1, `${slug} overflowX=${audit.overflowX}px`);
      assert.deepEqual(audit.leakedHidden, [], `${slug} leaked [hidden]: ${audit.leakedHidden}`);
      assert.deepEqual(audit.overlaps, [], `${slug} flex overlaps: ${audit.overlaps}`);
      assert.deepEqual(audit.wrappedMeta, [], `${slug} wrapped meta cells: ${audit.wrappedMeta}`);

      const layoutChecks = await cdp.evaluate(`(() => {
        const headerBtns = [...document.querySelectorAll('header button')].map((b) => (b.textContent || '').trim());
        const hasReloadOrAdd = headerBtns.some((t) => /reload|add row/i.test(t));
        const iconBadge = document.querySelector('[data-badge="icon"]');
        const textBadge = document.querySelector('[data-badge]:not([data-badge="icon"])');
        const badgeHeightDiff =
          iconBadge && textBadge
            ? Math.abs(iconBadge.getBoundingClientRect().height - textBadge.getBoundingClientRect().height)
            : 0;
        const locs = [...document.querySelectorAll('[data-gutter] [data-loc]')].map((el) => (el.textContent || '').trim());
        return { hasReloadOrAdd, badgeHeightDiff, locs };
      })()`);
      assert.equal(layoutChecks.hasReloadOrAdd, false, `${slug} should not render Reload/Add Row in header`);
      assert.ok(
        layoutChecks.badgeHeightDiff <= 1,
        `${slug} icon/text badge height mismatch: ${layoutChecks.badgeHeightDiff}px`,
      );
      assert.ok(layoutChecks.locs.includes(":2"), `${slug} missing :2 gutter loc`);
    }

    const badNet = spy.getCalls().filter((c) => (c.status && c.status >= 400) || c.failed);
    assert.deepEqual(badNet, [], `HTTP errors: ${JSON.stringify(badNet)}`);
    assert.deepEqual(cdp.exceptions, [], `Exceptions: ${JSON.stringify(cdp.exceptions)}`);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
