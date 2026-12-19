import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const node = (cwd, ...args) =>
  execFileSync(process.execPath, args, {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
  });
const npm = process.env.npm_execpath;
const [{ filename, shasum }] = JSON.parse(
  node(".", npm, "pack", "--json", "--ignore-scripts"),
);
console.log(filename, shasum);
const root = mkdtempSync(join(tmpdir(), "metricraft-"));
const args = process.argv.slice(2);
if (args.length) args[2] = Number(args[2]);

function install(name) {
  const cwd = join(root, name);
  mkdirSync(cwd);
  writeFileSync(join(cwd, "package.json"), '{"type":"module","private":true}');
  node(
    cwd,
    npm,
    "install",
    "--offline",
    "--ignore-scripts",
    "--no-audit",
    "--no-fund",
    join(process.cwd(), filename),
  );
  copyFileSync("tests/consumer.ts", join(cwd, "consumer.ts"));
  node(
    cwd,
    join(process.cwd(), "node_modules/typescript/bin/tsc"),
    "--module",
    "NodeNext",
    "--target",
    "ES2022",
    "--strict",
    "consumer.ts",
  );
  return cwd;
}

try {
  const cwd = install("node");
  console.log(
    node(
      cwd,
      "--input-type=module",
      "-e",
      'import { run } from "./consumer.js"; await run(...' +
        JSON.stringify(args) +
        ")",
    ),
  );
  const web = install("browser");
  const entry = fileURLToPath(
    node(
      web,
      "--input-type=module",
      "-e",
      'console.log(import.meta.resolve("@metricraft/sdk"))',
    ).trim(),
  );
  const files = new Map([["/consumer.js", join(web, "consumer.js")]]);
  for (const file of [
    "index.js",
    "builder.js",
    "_bindings.js",
    "builder_bg.wasm",
  ])
    files.set("/sdk/" + file, join(entry, "..", file));
  const server = createServer((req, res) => {
    if (req.url === "/favicon.ico") return res.writeHead(204).end();
    if (req.url === "/") {
      res.setHeader("Content-Type", "text/html");
      return res.end(
        '<script type="importmap">{"imports":{"@metricraft/sdk":"/sdk/index.js"}}</script>',
      );
    }
    if (!files.has(req.url)) return res.writeHead(404).end();
    res.setHeader(
      "Content-Type",
      req.url.endsWith(".wasm") ? "application/wasm" : "text/javascript",
    );
    res.end(readFileSync(files.get(req.url)));
  });
  const browser = await chromium.launch({
    executablePath: process.env.CHROME_PATH,
    channel: "chrome",
  });
  try {
    await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
    const page = await browser.newPage();
    page.on("console", (msg) => console.log("browser", msg.text()));
    await page.goto("http://127.0.0.1:" + server.address().port);
    await page.evaluate(
      async (args) => (await import("/consumer.js")).run(...args),
      args,
    );
  } finally {
    server.close();
    await browser.close();
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
