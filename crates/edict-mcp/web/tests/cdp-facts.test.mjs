// @ts-check
import assert from "node:assert/strict";
import test from "node:test";
import { attachSessionSpy, findChromeBin, launchCdpSession, startWorkbenchServer } from "./cdp.mjs";

test("CDP facts: renders CI Facts, ACTIVE FACTS stat, and categorized append-only edge", async (t) => {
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

    const factsState = await cdp.evaluate(`(() => {
      const text = document.body?.textContent || '';
      return {
        hasHeading: /ci facts/i.test(text),
        hasBytes: text.includes('bytes.max'),
        hasCov: text.includes('cov.lines_bps') && text.includes('7000') && text.includes('10000'),
        hasKpi: /active facts/i.test(text),
      };
    })()`);
    await cdp.snap("facts-overview");
    assert.equal(factsState.hasHeading, true, "Missing CI Facts section");
    assert.equal(factsState.hasBytes, true, "Missing bytes.max fact row");
    assert.equal(factsState.hasCov, true, "Missing cov.lines_bps bounds");
    assert.equal(factsState.hasKpi, true, "Missing ACTIVE FACTS stat card");

    // Click append edge at bottom of CI Facts card -> auto-infers "fact" & appends as +new
    await cdp.evaluate(`document.querySelector('[data-ref="card-facts"] [data-edge]')?.click()`);
    await cdp.waitFor(`!document.querySelector('[data-ref="card-facts"] [data-edge-form]')?.hidden`);
    const kindVal = await cdp.evaluate(
      `document.querySelector('[data-ref="card-facts"] select[name="row_kind"]')?.value`,
    );
    assert.equal(kindVal, "fact", "Categorized CI Facts edge should auto-infer fact");
    await cdp.snap("facts-append-open");

    await cdp.evaluate(`document.querySelector('[data-ref="card-facts"] [data-ref="edge-stage"]')?.click()`);
    await cdp.waitFor(`(document.body?.textContent || '').includes('+new')`);

    const badNet = spy.getCalls().filter((c) => (c.status && c.status >= 400) || c.failed);
    assert.deepEqual(badNet, [], `HTTP errors: ${JSON.stringify(badNet)}`);
    assert.deepEqual(cdp.exceptions, [], `Exceptions: ${JSON.stringify(cdp.exceptions)}`);
  } finally {
    await cdp.close();
    await srv.close();
  }
});
