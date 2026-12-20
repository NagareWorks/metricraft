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
  assert.equal(await page.locator("[data-api-entry]").count(), 130);
  await screenshot(page, "sdk");
  for (const [id, count] of [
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
  ]) {
    assert.equal(await page.locator("#ts-" + id + " tbody tr").count(), count);
  }
  assert.equal(await page.locator("#ts-encode").count(), 0);
  await page.goto(base + "en/reference/typescript/#ts-query-replacemany");
  await page.waitForSelector("#ts-query-replacemany[open]");
  await screenshot(page, "edit");
  await page.click("[data-language-switch]");
  await page.waitForURL("**/zh/reference/typescript/#ts-query-replacemany");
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
  await switchTo(tab, "Python");
  await page.goto(base + "en/");
  await page.click(api);
  assert.equal(await selected(page), "Python");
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
  assert.deepEqual(errors, []);
  console.log(
    "Passed SDK navigation, reload, new tab, locales, storage fallback, legacy anchor and mobile checks.",
  );
} finally {
  await browser.close();
}
