// Run after the Astro build, against a local preview.
import assert from "node:assert/strict";
import { chromium } from "playwright-core";
import { join } from "node:path";

const base = process.argv[2] || "http://127.0.0.1:4321/metricraft/";
const browser = await chromium.launch({
  channel: "chrome",
  executablePath: process.env.CHROME_PATH,
});
const errors = [];
const screenshot = async (page, name) => {
  if (!process.env.SCREENSHOTS) return;
  await page.evaluate(() => document.fonts.ready.then(() => true));
  await page.screenshot({ path: join(process.env.SCREENSHOTS, name + ".png") });
};
try {
  const context = await browser.newContext({
    viewport: { width: 1366, height: 900 },
    locale: "en-US",
  });
  context.on("weberror", (e) => errors.push(e.error().message));
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const api = ".header-nav [data-sdk-nav]";
  const selected = (p) =>
    p.locator("#sdk-language option:checked").textContent();
  async function switchTo(p, name) {
    await p.selectOption("#sdk-language", { label: name });
    await p.waitForURL(
      name === "Python" ? "**/reference/api/" : "**/reference/typescript/",
    );
    assert.equal(await selected(p), name);
  }
  await page.goto(base + "en/");
  assert.equal((await page.textContent(api)).trim(), "API Reference");
  await screenshot(page, "home");
  await page.click(api);
  assert.equal(await selected(page), "Python");
  await switchTo(page, "TypeScript");
  await page.goBack();
  assert.equal(await selected(page), "Python");
  await switchTo(page, "TypeScript");
  await page.reload();
  assert.equal(await selected(page), "TypeScript");
  const directory = page.locator(".api-directory [data-api-redirect]");
  const links = await directory.evaluateAll((links) =>
    links.map((a) => ({ id: a.id, url: a.href })),
  );
  const generic = /^ts-(?:function|aggregate)-/;
  assert.equal(links.filter(({ id }) => !generic.test(id)).length, 130);
  assert.ok(links.filter(({ id }) => generic.test(id)).length > 230);
  assert.equal(new Set(links.map((l) => l.id)).size, links.length);
  assert.equal(await page.locator(".api-category-grid > a").count(), 15);
  assert.equal(await page.locator("#ts-encode").count(), 0);
  await screenshot(page, "sdk");
  await page.goto(base + "en/reference/typescript/#api-methods");
  await page.waitForSelector("#api-methods[open]");
  await page.locator("#api-methods summary").click();
  await page.goto(base + "en/reference/typescript/#api-query");
  await page.waitForSelector("#api-methods[open] #api-query");
  const counts = new Map([
    ["querybuilder-sum", 1],
    ["session-compile", 1],
    ["session-parse", 1],
    ["session-parsesource", 1],
    ["queryrange", 5],
    ["series", 2],
    ["databaseclient-query", 3],
    ["clientconfig", 9],
    ["databaseclient-labelvalues", 3],
    ["insertdata", 3],
    ["querybuilder-function", 2],
    ["querybuilder-aggregate", 2],
    ["sessionoptions", 7],
    ["query-rewrite", 4],
    ["nodefilter", 4],
    ["function-count_gt_over_time", 2],
    ["aggregate-topk", 2],
    ["function-label_replace", 5],
  ]);
  for (const url of new Set(links.map((l) => l.url.split("#")[0]))) {
    await page.goto(url);
    assert.equal(await selected(page), "TypeScript");
    const entries = await page
      .locator(".api-method")
      .evaluateAll((items) =>
        items.map((el) => [el.id, el.querySelectorAll("tbody tr").length]),
      );
    assert.deepEqual(
      entries.map(([id]) => id).sort(),
      links
        .filter((l) => l.url.startsWith(url + "#"))
        .map((l) => l.id)
        .sort(),
    );
    for (const [id, n] of entries) {
      const key = id.slice(3);
      if (counts.has(key)) {
        assert.equal(n, counts.get(key), id);
        counts.delete(key);
      }
    }
  }
  assert.equal(counts.size, 0);
  await page.goto(base + "en/reference/typescript/rollups/");
  await page.selectOption("#sdk-language", { label: "Python" });
  await page.waitForURL("**/reference/api/rollups/");
  await page.selectOption("#sdk-language", { label: "TypeScript" });
  await page.waitForURL("**/reference/typescript/rollups/");
  await page.goto(base + "en/reference/typescript/#ts-query-replacemany");
  await page.waitForSelector("#ts-query-replacemany[open]");
  await screenshot(page, "edit");
  await page.click("[data-language-switch]");
  await page.waitForURL(
    "**/zh/reference/typescript/diagnostics/#ts-query-replacemany",
  );
  assert.equal((await page.textContent(api)).trim(), "API 文档");
  assert.equal(await selected(page), "TypeScript");
  const tab = await context.newPage();
  await tab.goto(base + "zh/");
  await tab.click(api);
  assert.equal(await selected(tab), "TypeScript");
  await tab.goto(base + "reference/api/#api-querybuilder-parse");
  await tab.waitForSelector("#api-querybuilder-parse[open]");
  assert.equal(await selected(tab), "Python");
  await tab.setViewportSize({ width: 390, height: 844 });
  await tab.click("#menu-open");
  await tab.click(".mobile-sections [data-sdk-nav]");
  await tab.waitForURL("**/zh/reference/typescript/");
  await screenshot(tab, "mobile");
  await tab.goto(base + "zh/reference/typescript/diagnostics/");
  for (const width of [360, 390, 430]) {
    await tab.setViewportSize({ width, height: 844 });
    await tab.locator("#ts-query-replacemany summary").click();
    if (width === 390) {
      await tab
        .locator("#ts-query-replacemany")
        .evaluate((el) => el.scrollIntoView());
      await screenshot(tab, "mobile-edit");
    }
    assert.ok(
      await tab.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    );
    await tab.locator("#ts-query-replacemany summary").click();
  }
  await tab.selectOption("#sdk-language", { label: "Python" });
  await tab.waitForURL("**/zh/reference/api/diagnostics/");
  await page.goto(base + "en/");
  await page.click(api);
  assert.equal(await selected(page), "Python");
  await page.goto(base + "en/");
  assert.doesNotMatch(
    await page.innerText("main"),
    /uv add|TypeScript preview/,
  );
  await page.click(".header-nav a:first-child");
  await page.waitForURL("**/en/install/");
  assert.equal(
    await page
      .locator(".sidebar a")
      .first()
      .textContent()
      .then((s) => s.trim()),
    "Get the SDK",
  );
  assert.doesNotMatch(
    await page.innerText(".sidebar"),
    /Use language extensions/,
  );
  for (const [sdk, commands] of Object.entries({
    python: ["uv add metricraft", "python -m pip install metricraft"],
    typescript: [
      "npm install @metricraft/sdk",
      "pnpm add @metricraft/sdk",
      "yarn add @metricraft/sdk",
      "bun add @metricraft/sdk",
    ],
  })) {
    await page.click(".installer [data-sdk=" + sdk + "]");
    for (const [i, command] of commands.entries()) {
      await page.locator(".managers:visible button").nth(i).click();
      assert.equal(await page.textContent(".installer pre:visible"), command);
    }
  }
  await page.reload();
  assert.equal(
    await page.textContent(".installer pre:visible"),
    "npm install @metricraft/sdk",
  );
  await page.goto(base + "en/playground/#reopen-a-saved-query");
  await page.waitForSelector("#lab-guide[open] #reopen-a-saved-query");
  await page.keyboard.press("Escape");
  await page.goto(base + "zh/playground/");
  await page.goto(base + "zh/playground/#try-the-default-data");
  await page.waitForSelector("#lab-guide[open] #try-the-default-data");
  await page.keyboard.press("Escape");
  await page.waitForSelector("#run-query:enabled");
  const fits = async () =>
    assert.ok(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth &&
          document.documentElement.scrollHeight <= innerHeight,
      ),
    );
  await fits();
  assert.equal(await page.locator("#result-rows tr").count(), 2);
  await page.click('[aria-controls="typescript-output"]');
  await page.click("#try-regex");
  assert.match(await page.innerText("#typescript-output"), /whereRegex/);
  assert.match(await page.textContent("#promql-output"), /instance=~/);
  await page.click("#run-query");
  assert.equal(await page.locator("#result-rows tr").count(), 1);
  await page.click('[data-open-dialog="lab-guide"]');
  await page.waitForSelector("#lab-guide[open] h2");
  await page.keyboard.press("Escape");
  await page.click('[data-open-dialog="lab-import"]');
  await page.fill(
    "#query-source",
    'sum by (service) (rate(http_requests_total{environment="production"}[5m])) > 2',
  );
  await page.click("#load-source");
  await page.waitForSelector("#lab-import", { state: "hidden" });
  assert.equal(await page.inputValue("#lab-threshold"), "2");
  await page.click('[data-open-dialog="lab-dataset"]');
  const samples = await page.inputValue("#sample-data");
  await page.fill("#sample-data", "[");
  assert.ok(await page.isDisabled("#run-query"));
  await page.fill("#sample-data", samples);
  await page.keyboard.press("Escape");
  await page.click("#run-query");
  assert.equal(await page.locator("#result-rows tr").count(), 1);
  for (const width of [320, 390, 768]) {
    await page.setViewportSize({ width, height: 780 });
    for (const name of ["builder", "preview", "results"]) {
      await page.click("[data-pane-target=" + name + "]");
      assert.ok(await page.isVisible(".lab-" + name));
      await fits();
    }
    await page.click("[data-pane-target=builder]");
    await page.click("#run-query");
    assert.ok(await page.isVisible("#result-chart svg"));
  }
  await page.setViewportSize({ width: 1366, height: 900 });
  await page.addInitScript(() =>
    Object.defineProperty(window, "localStorage", {
      get() {
        throw new Error("blocked");
      },
    }),
  );
  await page.goto(base + "zh/reference/api/");
  await switchTo(page, "TypeScript");
  await switchTo(page, "Python");
  await page.goto(base + "zh/install/");
  await page.click(".installer [data-sdk=typescript]");
  assert.equal(
    await page.textContent(".installer pre:visible"),
    "npm install @metricraft/sdk",
  );
  assert.deepEqual(errors, []);
  console.log(
    "Passed installation tabs, workspace, SDK navigation, reload, new tab, locales, storage fallback, legacy anchor and mobile checks.",
  );
} finally {
  await browser.close();
}
