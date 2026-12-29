// Read the public TypeScript surface without requiring a Rust build for docs development.
import { readFileSync, writeFileSync } from "node:fs";
import assert from "node:assert/strict";
import ts from "typescript";
import { languageCalls, fluentExample } from "./sdk-calls.mjs";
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

// Declared SDK members and callable query-language functions are separate inventories.
const categories = {
  construction:
    "open QueryBuilder Session Session.parse Session.parseSource Session.compile Session.close Query Query.build Query.free ParseError fromMetric fromScalar fromNumericLiteral fromDuration fromString fromTuple function",
  selectors:
    "fromLabels orSelector where whereEq whereNe whereRegex whereNotRegex",
  aggregation: "aggregate sum by without limit",
  operators:
    "div add sub mul mod pow atan2 eq ne ge lt le gt and or unless bitAnd bitOr bitXor default if ifNot trimUpper trimLower negative positive parenthesize bool on ignoring groupLeft groupRight groupLeftAll groupRightAll fill fillLeft fillRight between",
  time: "range subquery offset at anchored smoothed",
  rollups: "rate",
  labels: "keepMetricNames",
  templates: "reference templateCall template with",
  diagnostics:
    "Validation RuleFile RuleGroup Rule Session.inspectRules RuleEdit RuleChange RulePreview Session.previewRules Diagnostic Session.diagnose Query.diagnose NodeFilter PositionMap Edit Query.atPath Query.sharesNode Query.replaceMany Query.nodeKind Query.valueType Query.fields Query.analyze Query.toDebugJSON Query.positions Query.children Query.find Query.replaceAt Query.rewrite Query.renderSource Query.resolve Query.validate",
  client:
    "instantQuery queryRange DatabaseClient createClient DatabaseClient.query DatabaseClient.queryRange DatabaseClient.isClosed DatabaseClient.close DatabaseClient.labels DatabaseClient.labelValues DatabaseClient.series DatabaseClient.health DatabaseClient.insert",
  configuration:
    "Dialect Feature SessionOptions ClientConfig QueryOptions MetadataOptions InsertOptions",
  models:
    "Timestamp Sample Series Histogram QueryData QueryResult MetadataResult InsertData BackendError SelectorInput",
};
const categoryOf = new Map();
for (const [category, keys] of Object.entries(categories)) {
  for (const key of keys.split(" ")) {
    assert.ok(!categoryOf.has(key), "Repeated SDK entry: " + key);
    categoryOf.set(key, category);
  }
}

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
    const category = categoryOf.get(group === "QueryBuilder" ? name : key);
    assert.ok(category, "Uncategorized SDK entry: " + key);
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
      category,
      signature,
      parameters,
      fields,
      id: "ts-" + key.toLowerCase().replace(".", "-"),
      purpose: local(doc.purpose),
      notes: doc.notes ? local(doc.notes) : "",
      returns: result,
      badges: [],
      example: group === "QueryBuilder" ? fluentExample(name, category) : "",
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
  const api = JSON.parse(
    read("website/.generated/api" + (locale === "zh" ? ".zh" : "") + ".json"),
  );
  data.push(...languageCalls(api, locale));
  writeFileSync(
    new URL("../.generated/sdk." + locale + ".json", import.meta.url),
    JSON.stringify(data),
  );
}
assert.equal(categoryOf.size, names.size);
assert.deepEqual([...names].sort(), Object.keys(descriptions).sort());
console.log(
  "Checked " + names.size + " TypeScript API entries in both languages.",
);

if (process.argv.includes("--check-dist"))
  await import("./check-sdk-examples.mjs");
