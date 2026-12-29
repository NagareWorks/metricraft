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
import { chromium, firefox, webkit } from "playwright-core";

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
const fixtures = args[0] === "--isolated-fixtures";
if (fixtures) args.shift();
const matrix = args[0] === "--matrix";
if (matrix) args.shift();
if (matrix && args.length !== 3)
  throw new Error("The matrix requires live fixtures");
if (args.length) args[2] = Number(args[2]);
if (fixtures) {
  if (args.length !== 3)
    throw new Error("Expected two fixture endpoints and time");
  args.push(true);
}
args.unshift(
  JSON.parse(readFileSync("../tests/conformance/client_times.json", "utf8")),
  JSON.parse(readFileSync("../go/testdata/queries.json", "utf8")),
  JSON.parse(readFileSync("../tests/conformance/diagnostics.json", "utf8")),
  readFileSync("../tests/conformance/rules.yaml", "utf8"),
);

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
  if (name === "node") {
    writeFileSync(
      join(cwd, "pure.ts"),
      'import { open, createClient } from "@metricraft/sdk";\nconst c=createClient({url:"https://example.invalid",dialect:"promql",headers:new Headers()}); c.close(); void open;',
    );
    node(
      cwd,
      join(process.cwd(), "node_modules/typescript/bin/tsc"),
      "--module",
      "NodeNext",
      "--target",
      "ES2022",
      "--lib",
      "ES2022",
      "--typeRoots",
      join(process.cwd(), "node_modules/@types"),
      "--types",
      "node",
      "--strict",
      "--noEmit",
      "pure.ts",
    );
  }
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
  writeFileSync(
    join(cwd, "main.mjs"),
    'import { run } from "./consumer.js"; await run(...' +
      JSON.stringify(args) +
      ")",
  );
  return cwd;
}

function runtime(name, exe, options = []) {
  const cwd = install(name);
  console.log(
    name,
    execFileSync(exe, ["--version"], { encoding: "utf8", cwd }).trim(),
  );
  execFileSync(exe, [...options, "main.mjs"], { cwd, stdio: "inherit" });
}

async function browserTest(engine) {
  const web = install(engine.name());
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
    "client.js",
    "samples.js",
    "index.js",
    "dsl.js",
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
  const browser = await engine.launch(
    engine === chromium
      ? { executablePath: process.env.CHROME_PATH, channel: "chrome" }
      : {},
  );
  console.log(engine.name(), browser.version());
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
}

try {
  runtime("node", process.execPath);
  if (matrix) runtime("bun", "bun");
  await browserTest(chromium);
  if (matrix) {
    runtime("deno", "deno", [
      "run",
      "--no-config",
      "--no-lock",
      "--node-modules-dir=manual",
      "--allow-read=.",
      "--allow-net=127.0.0.1",
    ]);
    await browserTest(firefox);
    await browserTest(webkit);
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
