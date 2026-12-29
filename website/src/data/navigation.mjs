import apiCategories from "./api-categories.json";
import { categories as goCategories } from "../../scripts/go-descriptions.mjs";
import chinese from "./navigation.zh.json";
import { localizedPath, localizedSource } from "./locales.mjs";
export const repository = "https://github.com/NagareWorks/metricraft";
export const typescriptRoot = "reference/typescript";
export const pythonRoot = "reference/api";
export const goRoot = "reference/go";
export const sdks = { python: "Python", typescript: "TypeScript", go: "Go" };
export function apiRoot(sdk) {
  if (sdk === "go") return goRoot;
  return sdk === "typescript" ? typescriptRoot : pythonRoot;
}
export function sdkPage(slug, sdk) {
  const root = apiRoot(sdk);
  const category = slug === "reference/models" ? "models" : slug.split("/")[2];
  if (category === "models" && sdk === "python") return "reference/models";
  const target = root + "/" + category;
  return category && pages.some((p) => p.slug === target) ? target : root;
}
export const groups = [
  {
    title: "Start here",
    pages: [
      {
        slug: "install",
        source: "docs/install.md",
        title: "Get the SDK",
        description:
          "Choose a language and package manager to install MetriCraft in your project.",
      },
      {
        slug: "guides/go",
        source: "docs/go.md",
        title: "Install and use Go",
        parent: "install",
        description:
          "Install the Go module and static library, edit a saved alert and prepare an HTTP request.",
      },
      {
        slug: "getting-started",
        source: "docs/getting-started.md",
        title: "Your first query",
        description:
          "Calculate requests per second for each service and try the query on sample data.",
      },
      {
        slug: "concepts",
        source: "docs/concepts.md",
        title: "Reuse a query",
        description:
          "Use one request rate for a chart and an alert. Learn when to build a string and when to send it.",
      },
    ],
  },
  {
    title: "Work with the SDK",
    pages: [
      {
        slug: "guides/building-queries",
        source: "docs/building-queries.md",
        title: "Build queries",
        description:
          "Filter metrics by label, calculate rates and group the results by service.",
      },
      {
        slug: "guides/client",
        source: "docs/client-guide.md",
        title: "Run a query",
        description:
          "Send a query to Prometheus or VictoriaMetrics and read the result in Python.",
      },
      {
        slug: "guides/configurable-queries",
        source: "docs/configurable-query-contract.md",
        title: "Handle form inputs",
        description:
          "Decide which fields people can change and pass their selections to the builder.",
      },
      {
        slug: "guides/language-support",
        source: "docs/language-support.md",
        title: "Language support",
        description:
          "Check which queries your server can run and which features you need to enable.",
      },
    ],
  },
  {
    title: "Examples",
    pages: [
      {
        slug: "playground",
        source: "docs/playground.md",
        title: "Query playground",
        description:
          "Adjust filters, preview PromQL and SDK code, then run the query on local samples.",
      },
      {
        slug: "examples/structured-selections",
        source: "docs/examples/01_configurable_query/README.md",
        title: "From form to Python",
        description:
          "Build a query from the filters someone picked on a dashboard.",
      },
      {
        slug: "examples/saved-queries",
        source: "docs/examples/02_saved_query/README.md",
        title: "Save and reload a query",
        description:
          "Store a query in SQLite and read it back when you need it.",
      },
      {
        slug: "examples/rule-preview",
        source: "docs/examples/04_rule_preview/README.md",
        title: "Preview rule edits",
        description:
          "Fix a broken alert and narrow a recording rule, then check the whole file before deploying it.",
      },
    ],
  },
  {
    title: "Reference",
    pages: [
      {
        slug: "reference/api",
        source: "docs/api-reference.md",
        title: "Python API",
        description:
          "Search by method name or choose a category to check parameters, defaults and return values.",
      },
      {
        slug: goRoot,
        source: "docs/go-api.md",
        title: "Go API",
        description:
          "Look up Go functions, types and methods for building, parsing and editing immutable queries.",
        parent: pythonRoot,
        sdk: "go",
      },
      ...apiCategories
        .filter(({ id }) => Object.hasOwn(goCategories, id))
        .map(({ id, title, description }) => ({
          slug: goRoot + "/" + id,
          source: "docs/go-api.md",
          title: id === "diagnostics" ? "Search, edits & errors" : title,
          description:
            id === "diagnostics"
              ? "Search the immutable tree, replace selected paths and inspect parse errors."
              : id === "rollups"
                ? "Calculate a per-second rate over a range of samples."
                : description,
          apiCategory: id,
          sdk: "go",
          parent: pythonRoot,
        })),
      {
        slug: "reference/typescript",
        source: "docs/typescript.md",
        title: "TypeScript API",
        description:
          "Build or edit a query, then fetch a single result or a time series in Node or the browser.",
        parent: "reference/api",
        sdk: "typescript",
      },
      ...[
        ...apiCategories,
        {
          id: "models",
          title: "Models & shared types",
          description:
            "Read sample values, time series, response metadata and backend errors.",
        },
      ].map((category) => ({
        slug: typescriptRoot + "/" + category.id,
        title: category.title,
        description:
          category.id === "configuration"
            ? "Configure sessions, server URLs, timeouts and request options."
            : category.description,
        apiCategory: category.id,
        sdk: "typescript",
        parent: pythonRoot,
        source: "docs/typescript.md",
      })),
      ...apiCategories.map((category) => ({
        slug: `reference/api/${category.id}`,
        source: `docs/reference/${category.id}.md`,
        title: category.title,
        description: category.description,
        apiCategory: category.id,
        parent: "reference/api",
      })),
      {
        slug: "reference/models",
        source: "docs/models.md",
        title: "Models & shared types",
        parent: "reference/api",
        description:
          "Look up the fields in a response, format samples for writes and handle errors.",
      },
    ],
  },
  {
    title: "Under the hood",
    pages: [
      {
        slug: "internals/architecture",
        source: "docs/architecture.md",
        title: "Architecture",
        description:
          "Follow a Python call into the Rust query builder and see how the client sends the result.",
      },
      {
        slug: "internals/memory",
        source: "docs/memory.md",
        title: "Sharing and memory",
        description:
          "See which parts of a query are shared and measure the cost of keeping earlier versions.",
      },
      {
        slug: "internals/benchmarks",
        source: "benchmarks/README.md",
        title: "Performance measurements",
        description:
          "Measure the time and memory it takes to build a query and turn it into text.",
      },
      {
        slug: "internals/backend-validation",
        source: "docs/backend-validation.md",
        title: "Backend verification",
        description:
          "Run generated queries on Prometheus and VictoriaMetrics and compare the results with expected values.",
      },
      {
        slug: "internals/comparison",
        source: "docs/api-comparison.md",
        title: "Compared with Grafana",
        description:
          "See how the same query looks in MetriCraft and Grafana’s PromQL builder.",
      },
      {
        slug: "contributing",
        source: "CONTRIBUTING.md",
        title: "Contribute",
        description:
          "Set up the project, test a change and open a pull request.",
      },
    ],
  },
];
export const pages = groups.flatMap((group) =>
  group.pages.map((page) => ({ ...page, group: group.title })),
);
export function isApiPage(slug = "") {
  return pages.some(
    (page) =>
      page.slug === slug &&
      (page.slug === "reference/api" ||
        ("parent" in page && page.parent === "reference/api")),
  );
}
export function localizedPage(page, locale = "en") {
  if (locale === "en") return page;
  const translation =
    chinese.pages[page.slug] ??
    (page.apiCategory && page.sdk
      ? chinese.pages[sdkPage(page.slug, "python")]
      : undefined);
  if (!translation) throw new Error(`Missing Chinese navigation: ${page.slug}`);
  return {
    ...page,
    title: translation[0],
    description: translation[1],
    source: localizedSource(page.source, locale),
    group: chinese.groups[page.group] || page.group,
  };
}
export function sectionFor(slug = "") {
  if (!slug) return "home";
  if (slug === "playground") return "playground";
  return isApiPage(slug) ? "api" : "guide";
}

function isGuideLink(page) {
  return sectionFor(page.slug) === "guide" && !page.parent;
}
export const guidePages = pages.filter(isGuideLink);

export function sectionGroups(current = "", locale = "en") {
  const section = sectionFor(current);
  if (section === "api") {
    const sdk = pages.find((p) => p.slug === current)?.sdk ?? "python";
    const root = apiRoot(sdk);
    const reference = pages
      .filter((p) => isApiPage(p.slug) && (p.sdk ?? "python") === sdk)
      .map((p) => localizedPage(p, locale));
    const connection = [
      root + "/client",
      root + "/configuration",
      sdk === "python" ? "reference/models" : root + "/models",
    ];
    return [
      {
        title: sdks[sdk] + " API",
        pages: reference
          .filter((p) => p.slug === root)
          .map((p) => ({ ...p, title: locale === "zh" ? "概览" : "Overview" })),
      },
      {
        title: sdk === "go" ? "Builder & Query" : "QueryBuilder",
        pages: reference.filter(
          (p) => p.slug !== root && !connection.includes(p.slug),
        ),
      },
      {
        title: locale === "zh" ? "客户端与数据类型" : "Client & types",
        pages: reference.filter((p) => connection.includes(p.slug)),
      },
    ].filter((group) => group.pages.length);
  }
  if (section !== "guide") return [];
  return groups
    .map((group) => ({
      title: locale === "zh" ? chinese.groups[group.title] : group.title,
      pages: group.pages
        .filter(isGuideLink)
        .map((page) => localizedPage(page, locale)),
    }))
    .filter((group) => group.pages.length);
}
export function href(slug = "", locale = "en") {
  return localizedPath(import.meta.env.BASE_URL, slug, locale);
}
export function asset(path = "") {
  return `${import.meta.env.BASE_URL.replace(/\/$/, "")}/${path}`;
}
