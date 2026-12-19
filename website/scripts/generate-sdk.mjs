// Read the public TypeScript surface without requiring a Rust build for docs development.
import { readFileSync, writeFileSync } from "node:fs";
import assert from "node:assert/strict";
import ts from "typescript";
import descriptions from "./sdk-descriptions.json" with { type: "json" };

const read = (file) =>
  readFileSync(new URL("../../" + file, import.meta.url), "utf8");
function declarations(module) {
  const source = "typescript/src/" + module + ".ts";
  const { outputText, diagnostics } = ts.transpileDeclaration(read(source), {
    compilerOptions: { target: ts.ScriptTarget.ES2022 },
  });
  assert.deepEqual(
    diagnostics.map((d) => d.messageText),
    [],
  );
  if (process.argv.includes("--check-dist")) {
    assert.equal(
      outputText,
      read("typescript/dist/" + module + ".d.ts").replaceAll("\r\n", "\n"),
    );
  }
  return ts.createSourceFile(
    module + ".d.ts",
    outputText,
    ts.ScriptTarget.Latest,
    true,
  );
}
const file = declarations("index"),
  client = declarations("client"),
  dsl = declarations("dsl");
const text = (node) => node.getText();
const names = new Set();

function generate(locale) {
  const groups = new Map();
  const clientTypes = new Set(
    client.statements.filter((n) => n.name).map((n) => text(n.name)),
  );
  const local = (pair) => {
    const value = pair?.[locale === "en" ? 0 : 1];
    assert.ok(value, "Missing SDK translation: " + pair);
    return value;
  };
  function add(group, name, signature, members, result, fields = false) {
    const key = group === "SDK" ? name : group + "." + name;
    const doc = descriptions[key];
    assert.ok(doc, "Missing API entry: " + key);
    names.add(key);
    const parameters = members.map((p) => {
      const name = text(p.name);
      return {
        name,
        display:
          (p.dotDotDotToken ? "..." : "") + name + (p.questionToken ? "?" : ""),
        type: text(p.type),
        default: p.questionToken ? local(doc.defaults[name]) : null,
        description: local(doc.params[name]),
      };
    });
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push({
      name,
      signature,
      parameters,
      fields,
      id: "ts-" + key.toLowerCase().replace(".", "-"),
      purpose: local(doc.purpose),
      notes: doc.notes ? local(doc.notes) : "",
      returns: result,
      badges: [],
      example: "",
      source:
        group === "QueryBuilder" || name === "QueryBuilder"
          ? "typescript/src/dsl.ts"
          : clientTypes.has(group === "SDK" ? name : group)
            ? "typescript/src/client.ts"
            : "typescript/src/index.ts",
    });
  }
  const call = (parent, fn, method, result) => {
    const prefix =
      parent === "SDK"
        ? ["ParseError", "BackendError"].includes(fn)
          ? "new "
          : ""
        : parent + ".";
    const signature =
      prefix +
      fn +
      "(" +
      method.parameters.map(text).join(", ") +
      "): " +
      result;
    add(parent, fn, signature, method.parameters, result);
  };
  for (const node of [...file.statements, ...client.statements]) {
    if (ts.isImportDeclaration(node)) continue;
    if (ts.isExportDeclaration(node)) {
      if (node.moduleSpecifier?.text === "./client.js" && !node.exportClause)
        continue;
      assert.equal(text(node.exportClause), "{ QueryBuilder }");
      const builder = dsl.statements.find(ts.isClassDeclaration);
      assert.equal(text(builder.name), "QueryBuilder");
      add("SDK", "QueryBuilder", "class QueryBuilder", [], "", true);
      for (const method of builder.members.filter(ts.isMethodDeclaration))
        call("QueryBuilder", text(method.name), method, text(method.type));
      continue;
    }
    const name = text(node.name);
    if (ts.isFunctionDeclaration(node))
      call("SDK", name, node, text(node.type));
    else if (ts.isClassDeclaration(node)) {
      const constructor = node.members.find(ts.isConstructorDeclaration);
      call("SDK", name, constructor, name);
      assert.deepEqual(
        node.members.filter(ts.isPropertyDeclaration).map((m) => text(m.name)),
        name === "BackendError"
          ? ["status", "errorType"]
          : ["kind", "start", "end"],
      );
    } else if (ts.isTypeAliasDeclaration(node)) {
      add("SDK", name, text(node).replace(/^export |;$/g, ""), [], "", true);
    } else {
      assert.ok(ts.isInterfaceDeclaration(node));
      const fields = node.members.filter(ts.isPropertySignature);
      add("SDK", name, text(node).replace(/^export /, ""), fields, "", true);
      for (const method of node.members.filter(ts.isMethodSignature))
        call(name, text(method.name), method, text(method.type));
    }
  }
  return [...groups].map(([name, methods]) => ({ name, methods }));
}
for (const locale of ["en", "zh"]) {
  const data = generate(locale);
  writeFileSync(
    new URL("../.generated/sdk." + locale + ".json", import.meta.url),
    JSON.stringify(data),
  );
}
assert.deepEqual([...names].sort(), Object.keys(descriptions).sort());
console.log(
  "Checked " + names.size + " TypeScript API entries in both languages.",
);
