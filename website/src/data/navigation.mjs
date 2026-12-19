import apiCategories from "./api-categories.json";
import chinese from "./navigation.zh.json";
import { localizedPath, localizedSource } from "./locales.mjs";
export const repository = "https://github.com/NagareWorks/metricraft";
export const groups = [
  {
    title: "Start here",
    pages: [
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
          "Paste a saved query or start with the form. See the Python and PromQL side by side, then run the query on sample data.",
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
        slug: "examples/language-extensions",
        source: "docs/examples/03_language_extensions/README.md",
        title: "Use language extensions",
        description:
          "Enable an experimental feature, change a label or reuse an expression with WITH.",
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
        slug: "reference/typescript",
        source: "docs/typescript.md",
        title: "TypeScript API",
        description:
          "Build or edit a query, then fetch a single result or a time series in Node or the browser.",
        parent: "reference/api",
        apiCategory: "typescript",
      },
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
  const translation = chinese.pages[page.slug];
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

export const guidePages = pages.filter(
  (page) => sectionFor(page.slug) === "guide",
);

export function sectionGroups(current = "", locale = "en") {
  const section = sectionFor(current);
  if (section === "api") {
    const typescript = "reference/typescript";
    if (current === typescript)
      return [
        {
          title: "TypeScript",
          pages: pages
            .filter((p) => p.slug === typescript)
            .map((p) => localizedPage(p, locale)),
        },
      ];
    const reference = pages
      .filter((p) => isApiPage(p.slug) && p.slug !== typescript)
      .map((p) => localizedPage(p, locale));
    const connection = [
      "reference/api/client",
      "reference/api/configuration",
      "reference/models",
    ];
    return [
      {
        title: "Python API",
        pages: reference
          .filter((p) => p.slug === "reference/api")
          .map((p) => ({ ...p, title: locale === "zh" ? "概览" : "Overview" })),
      },
      {
        title: "QueryBuilder",
        pages: reference.filter(
          (p) => p.slug !== "reference/api" && !connection.includes(p.slug),
        ),
      },
      {
        title: locale === "zh" ? "客户端与数据类型" : "Client & types",
        pages: reference.filter((p) => connection.includes(p.slug)),
      },
    ];
  }
  if (section !== "guide") return [];
  return groups
    .map((group) => ({
      title: locale === "zh" ? chinese.groups[group.title] : group.title,
      pages: group.pages
        .filter((page) => sectionFor(page.slug) === "guide")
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
