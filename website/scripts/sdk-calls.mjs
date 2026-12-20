// A call example is not a new SDK method. Reuse the bilingual descriptions of
// the operations, but take positional arguments in the query language's order.
const vector = 'Q.fromMetric("queue_depth")';
const scalar = "number | QueryBuilder";
const label = "string";
const fields = {
  vectors: [
    "QueryBuilder",
    'Q.fromMetric("up"), Q.fromMetric("queue_depth")',
    "One or more instant vectors, passed separately.",
    "一个或多个瞬时向量，逐个传入。",
  ],
  series: [
    "QueryBuilder",
    vector,
    "Instant vector of input samples.",
    "输入的瞬时向量。",
  ],
  histogram: [
    "QueryBuilder",
    'Q.fromMetric("http_request_duration_seconds").rate("5m")',
    "Native histogram samples on Prometheus. Float samples are ignored. For MetricsQL functions that accept buckets, pass bucket series instead.",
    "在 Prometheus 上传入原生直方图，浮点样本会被忽略。支持分桶序列的 MetricsQL 函数可改传桶序列。",
  ],
  timestamp: [
    "QueryBuilder",
    'Q.fromMetric("process_start_time_seconds")',
    "Unix timestamps in seconds. Omit to use the evaluation time in UTC.",
    "以秒为单位的 Unix 时间戳。省略时使用查询求值时间，按 UTC 计算。",
  ],
  buckets: [
    "QueryBuilder",
    'Q.fromMetric("request_duration_seconds_bucket")',
    "Histogram samples or bucket series with their boundary labels.",
    "直方图样本或带有桶边界标签的序列。",
  ],
  window: [
    "QueryBuilder",
    vector + '.range("5m")',
    "Range vector. Call .range() with a positive lookbehind such as 5m.",
    "范围向量。用 .range() 指定正的回看时长，例如 5m。",
  ],
  scalar: [
    scalar,
    "1",
    "Numeric scalar or scalar expression.",
    "数值或标量表达式。",
  ],
  left: [scalar, "1", "First scalar to compare.", "要比较的第一个标量。"],
  right: [scalar, "2", "Second scalar to compare.", "要比较的第二个标量。"],
  k: [
    scalar,
    "5",
    "Number of series to select. Use a positive integer.",
    "要保留的序列数，使用正整数。",
  ],
  ratio: [
    scalar,
    "0.1",
    "Sampling fraction in [-1, 1]. Negative values select the complement.",
    "抽样比例，范围为 [-1, 1]，负数选择补集。",
  ],
  remainder: [
    label,
    '"group=other"',
    "Label assignment for the combined remainder, e.g. group=other.",
    "合并其余序列时使用的标签赋值，例如 group=other。",
  ],
  q: [
    scalar,
    "0.95",
    "Quantile, normally from 0 to 1.",
    "分位点，通常取 0 到 1。",
  ],
  quantiles: [
    scalar,
    "0.5, 0.95",
    "One or more quantiles, normally from 0 to 1. Pass each separately.",
    "一个或多个分位点，通常取 0 到 1，逐个传入。",
  ],
  threshold: [
    scalar,
    "20",
    "Threshold to compare with each sample.",
    "逐个样本进行比较时使用的阈值。",
  ],
  tolerance: [
    scalar,
    "3",
    "Nonnegative multiplier of median absolute deviation.",
    "中位数绝对偏差的非负倍数。",
  ],
  zScore: [
    scalar,
    "3",
    "Nonnegative absolute z-score limit.",
    "标准分数绝对值的非负上限。",
  ],
  fraction: [
    scalar,
    "0.1",
    "Fraction of extremes to trim, normally from 0 to 1.",
    "要裁去的极端值比例，通常为 0 到 1。",
  ],
  minimum: [scalar, "0", "Lower value bound.", "数值下限。"],
  maximum: [scalar, "100", "Upper value bound.", "数值上限。"],
  bound: [
    scalar,
    "0.5",
    "Histogram boundary for the requested share.",
    "计算占比时使用的直方图边界。",
  ],
  boundsLabel: [
    label,
    '"bounds"',
    "MetricsQL only. Label for lower and upper estimates.",
    "仅 MetricsQL 可用。用于标识上下界估计的标签。",
  ],
  nearest: [
    scalar,
    "0.1",
    "Rounding increment. Omit to round to integers.",
    "舍入步长。省略时取整。",
  ],
  smoothing: [
    scalar,
    "0.2",
    "Level smoothing factor between 0 and 1, exclusive.",
    "水平平滑系数，大于 0 小于 1。",
  ],
  trend: [
    scalar,
    "0.3",
    "Trend smoothing factor between 0 and 1, exclusive.",
    "趋势平滑系数，大于 0 小于 1。",
  ],
  seconds: [
    scalar,
    "3600",
    "Prediction horizon in seconds from the evaluation time.",
    "相对求值时刻的预测时长，单位为秒。",
  ],
  strategy: [
    scalar,
    "2",
    "Integration rule. 0 uses left rectangles, 1 right rectangles and 2 trapezoids (default).",
    "积分规则。0 为左矩形，1 为右矩形，2 为梯形，默认 2。",
  ],
  gap: [
    scalar,
    "60",
    "Maximum gap in seconds between consecutive samples counted toward the duration.",
    "计算持续时间时允许的相邻样本最大间隔，单位为秒。",
  ],
  confidence: [
    scalar,
    "0.95",
    "Confidence level between 0 and 1.",
    "置信水平，取 0 到 1。",
  ],
  result: [
    label,
    '"max"',
    "Choose min, max or avg. Omit to return all three.",
    "可选 min、max 或 avg，省略时返回三者。",
  ],
  candle: [
    label,
    '"close"',
    "Choose open, high, low or close. Omit for all four.",
    "可选 open、high、low 或 close，省略时返回四项。",
  ],
  functions: [
    "string | QueryBuilder",
    'Q.fromTuple("min_over_time", "max_over_time")',
    "One supported rollup name or a nonempty tuple of names.",
    "一个受支持的窗口函数名，或由函数名组成的非空元组。",
  ],
  mask: [scalar, "3", "Integer bit mask.", "整数位掩码。"],
  limit: [
    scalar,
    "10",
    "Maximum number of items to keep. Use a positive integer.",
    "最多保留的数量，使用正整数。",
  ],
  offset: [
    scalar,
    "2",
    "Number of series to skip, starting at zero.",
    "跳过的序列数，使用非负整数。",
  ],
  capacity: [
    "QueryBuilder",
    'Q.fromMetric("queue_capacity")',
    "Matching series with positive maximum capacity.",
    "与输入匹配的最大容量序列，容量应为正数。",
  ],
  seed: [
    scalar,
    "42",
    "Numeric random seed for reproducible samples.",
    "用于复现随机序列的数值种子。",
  ],
  timezone: [
    label,
    '"Asia/Shanghai"',
    "IANA time zone name.",
    "IANA 时区名称。",
  ],
  labels: [
    label,
    '"job", "instance"',
    "Label names in the desired order, as separate arguments.",
    "按所需顺序逐个传入标签名。",
  ],
  name: [label, '"requests"', "New metric name.", "新指标名。"],
  label: [
    label,
    '"job"',
    "Name of the label to read or change.",
    "要读取或修改的标签名。",
  ],
  outputLabel: [
    label,
    '"value"',
    "Output label for the observed value or requested quantile.",
    "记录观测值或分位点的结果标签名。",
  ],
  destination: [
    label,
    '"service"',
    "Destination label to write.",
    "写入的目标标签名。",
  ],
  source: [
    label,
    '"job"',
    "Label whose value supplies the input.",
    "提供原始值的标签名。",
  ],
  separator: [
    label,
    '"/"',
    "Text inserted between source values.",
    "连接各个源标签值时使用的分隔符。",
  ],
  regex: [
    label,
    '"(.*)"',
    "Regular expression applied to the label value.",
    "匹配标签值的正则表达式。",
  ],
  replacement: [
    label,
    '"$1"',
    "Replacement text. Use $1 for the first capture group.",
    "替换文本，$1 表示第一个捕获组。",
  ],
  pairs: [
    label,
    '"job", "service"',
    "Alternating source and destination label names. Supply complete pairs.",
    "交替传入源标签名和目标标签名，每两个参数为一对。",
  ],
  assignments: [
    label,
    '"env", "prod"',
    "Alternating label names and values. Supply complete pairs.",
    "交替传入标签名和值，每两个参数为一对。",
  ],
  mappings: [
    label,
    '"api", "web"',
    "Alternating old and new values. Supply complete pairs.",
    "交替传入原值和新值，每两个参数为一对。",
  ],
  indexes: [
    scalar,
    "0, 1",
    "Zero-based component indexes in the dotted metric name.",
    "指标名按点分隔后的分段下标，从 0 开始。",
  ],
  comparedLabels: [
    label,
    '"job", "service", "app"',
    "Two or more label names whose values must all match.",
    "至少两个标签名，要求这些标签的值全部相同。",
  ],
  infoSelector: [
    "QueryBuilder",
    'Q.fromLabels({ cluster: "prod" })',
    "Selector for the data labels to include.",
    "用于限定要加入的数据标签的选择器。",
  ],
};

// A trailing ? denotes an argument that can be omitted. A leading ... denotes
// positional arguments, not a JS array. Keep optional middle positions explicit.
const layouts = {
  time: "",
  now: "",
  start: "",
  end: "",
  step: "",
  query_range: "",
  vector: "scalar",
  topk: "k series",
  bottomk: "k series",
  limitk: "k series",
  limit_ratio: "ratio series",
  quantile: "q series",
  count_values: "outputLabel series",
  quantiles: "outputLabel ...quantiles series",
  outliers_mad: "tolerance series",
  outliersk: "k series",
  clamp: "series minimum maximum",
  clamp_min: "series minimum",
  clamp_max: "series maximum",
  histogram_fraction: "minimum maximum buckets",
  histogram_quantile: "q buckets boundsLabel?",
  histogram_quantiles: "outputLabel ...quantiles buckets",
  histogram_share: "bound buckets boundsLabel?",
  min_of: "left right",
  max_of: "left right",
  info: "series infoSelector?",
  round: "series nearest?",
  smooth_exponential: "series smoothing",
  double_exponential_smoothing: "window smoothing trend",
  holt_winters: "window smoothing trend",
  integral: "window strategy?",
  predict_linear: "window seconds",
  quantile_over_time: "q window",
  aggr_over_time: "functions window",
  count_values_over_time: "outputLabel window",
  duration_over_time: "window gap",
  quantiles_over_time: "outputLabel ...quantiles window",
  rollup_candlestick: "window candle?",
  alias: "series name",
  label_copy: "series ...pairs",
  label_move: "series ...pairs",
  label_set: "series ...assignments",
  label_map: "series label ...mappings",
  label_join: "series destination separator ...labels",
  label_graphite_group: "series ...indexes",
  label_match: "series label regex",
  label_mismatch: "series label regex",
  label_replace: "series destination replacement source regex",
  label_transform: "series label regex replacement",
  label_value: "series label",
  labels_equal: "series ...comparedLabels",
  drop_common_labels: "...vectors",
  range_normalize: "...vectors",
  buckets_limit: "limit buckets",
  limit_offset: "limit offset series",
  range_quantile: "q series",
  range_trim_outliers: "tolerance series",
  range_trim_spikes: "fraction series",
  range_trim_zscore: "zScore series",
  ru: "series capacity",
  timezone_offset: "timezone",
};
function layout(name, category) {
  if (Object.hasOwn(layouts, name)) return layouts[name];
  if (
    /^(hour|minute|year|month|day_of_month|day_of_week|day_of_year|days_in_month)$/.test(
      name,
    )
  )
    return "timestamp?";
  if (/^histogram_(avg|count|sum|stddev|stdvar)$/.test(name))
    return "histogram";
  if (/^(top|bottom)k_/.test(name)) return "k series remainder?";
  if (/^sort_by_label|^label_(del|keep|lowercase|uppercase)$/.test(name))
    return "series ...labels";
  if (/^hoeffding_bound/.test(name)) return "confidence window";
  if (/^(count|sum|share)_(gt|le|eq|ne)_over_time$/.test(name))
    return "window threshold";
  if (/^rollup/.test(name)) return "window result?";
  if (/^bitmap_/.test(name)) return "series mask";
  if (/^rand/.test(name)) return "seed?";
  return category.endsWith("rollups") ? "window" : "series";
}

const fluentExamples = {
  fromMetric: 'Q.fromMetric("up")',
  fromLabels: 'Q.fromLabels({ job: "api" })',
  whereEq: 'Q.fromMetric("up").whereEq("job", "api")',
  whereRegex: 'Q.fromMetric("up").whereRegex("job", "api|worker")',
  whereNotRegex: 'Q.fromMetric("up").whereNotRegex("env", "dev|test")',
  sum: 'Q.fromMetric("http_requests_total").rate("5m").sum({ by: ["service"] })',
  without: 'Q.fromMetric("up").sum().without("instance")',
  gt: 'Q.fromMetric("queue_depth").gt(10)',
  on: 'Q.fromMetric("errors").div(Q.fromMetric("requests")).on("service")',
  offset: 'Q.fromMetric("up").offset("1h")',
  rate: 'Q.fromMetric("http_requests_total").rate("5m")',
  subquery:
    'Q.fromMetric("http_requests_total").rate("5m").subquery("1h", "1m")',
  with: 'Q.reference("base").sum().with({ base: Q.fromMetric("up") })',
  templateCall:
    'Q.templateCall("r", [Q.fromMetric("requests_total")]).with({\n    r: Q.template(["x"], Q.reference("x").rate("5m"))\n  })',
};

function program(expression, mode, experimental = false) {
  const flags = experimental
    ? ', { features: ["promql-experimental-functions"] }'
    : "";
  return `import { open, QueryBuilder as Q } from "@metricraft/sdk";

const session = await open("${mode}"${flags});
try {
  const expression = ${expression};
  console.log(session.compile(expression).build());
} finally {
  session.close();
}`;
}

export function fluentExample(name, category) {
  return Object.hasOwn(fluentExamples, name)
    ? program(
        fluentExamples[name],
        category === "templates" ? "metricsql" : "promql",
      )
    : "";
}

export function languageCalls(api, locale) {
  const zh = locale === "zh";
  const pick = (en, cn) => (zh ? cn : en);
  const groups = { "Q.function": [], "Q.aggregate": [] };
  const categories = [
    "aggregation",
    "functions",
    "labels",
    "rollups",
    "metricsql-rollups",
    "transforms",
  ];
  const extras = [
    "time",
    "now",
    "start",
    "end",
    "step",
    "query_range",
    "start_timestamp",
    "vector",
  ];
  const skip = [
    "by",
    "without",
    "aggregate",
    "limit",
    "keep_metric_names",
    "moving_average",
  ];
  const builder = api.find((c) => c.name === "QueryBuilder");
  function add({ name, category, purpose, badges }, args, mode) {
    const aggregate = category === "aggregation";
    const op = aggregate ? "Q.aggregate" : "Q.function";
    const parameters = [],
      values = [];
    const optionalVectors = name === "range_normalize" || name === "union";
    const limitedQuantiles =
      name === "histogram_quantiles" && mode === "promql";
    for (const arg of args.split(" ").filter(Boolean)) {
      const name = arg.replace(/^\.\.\.|\?$/g, "");
      const [type, value, en, cn] = fields[name];
      let description = pick(en, cn);
      if (optionalVectors)
        description = pick(
          "Zero or more instant vectors, passed separately.",
          "零个或多个瞬时向量，逐个传入。",
        );
      if (name === "quantiles" && limitedQuantiles)
        description = pick(
          "Pass 1 to 10 quantiles separately, normally between 0 and 1.",
          "逐个传入 1 到 10 个分位点，通常取 0 到 1。",
        );
      parameters.push({
        name,
        display: arg,
        type: arg.startsWith("...") ? "(" + type + ")[]" : type,
        description,
        default:
          arg.endsWith("?") || optionalVectors ? pick("omitted", "省略") : null,
      });
      if (name !== "boundsLabel" || mode === "metricsql") values.push(value);
    }
    const experimental =
      mode === "promql" && badges.includes("prom_experimental");
    const call = [JSON.stringify(name), ...values].join(", ");
    const example = program(`${op}(${call})`, mode, experimental);
    const signature =
      op +
      "(" +
      [JSON.stringify(name), ...parameters.map((p) => p.display)].join(", ") +
      ")";
    const suffix = name === "histogram_quantiles" ? "-" + mode : "";
    groups[op].push({
      name,
      category,
      id: "ts-" + (aggregate ? "aggregate-" : "function-") + name + suffix,
      signature,
      parameters,
      fields: false,
      purpose,
      example,
      returns: "QueryBuilder",
      badges: badges.filter((b) => b !== "classmethod"),
      notes: experimental
        ? pick(
            "Enable promql-experimental-functions in the session and on Prometheus.",
            "请在会话和 Prometheus 上启用 promql-experimental-functions。",
          )
        : "",
      source: "typescript/src/dsl.ts",
    });
  }
  for (const method of builder.methods) {
    const { name, category, badges } = method;
    if (
      skip.includes(name) ||
      (!categories.includes(category) && !extras.includes(name))
    )
      continue;
    if (name === "histogram_quantiles") {
      const purpose = pick(
        "Estimate several histogram quantiles and label each result with its requested quantile.",
        "计算多个直方图分位数，用指定标签标识各个分位点。",
      );
      add(
        {
          ...method,
          purpose,
          category: "functions",
          badges: ["prom_only", "prom_experimental"],
        },
        "buckets outputLabel ...quantiles",
        "promql",
      );
      add(
        { ...method, purpose, badges: ["vm_only"] },
        layouts[name],
        "metricsql",
      );
      continue;
    }
    const callName = name === "query_range" ? "range" : name;
    add(
      { ...method, name: callName },
      layout(name, category),
      badges.includes("vm_only") ? "metricsql" : "promql",
    );
  }
  add(
    {
      name: "pi",
      category: "functions",
      badges: [],
      purpose: pick(
        "Return the mathematical constant π as a scalar.",
        "返回圆周率 π，结果为标量。",
      ),
    },
    "",
    "promql",
  );
  add(
    {
      name: "union",
      category: "transforms",
      badges: ["vm_only"],
      purpose: pick(
        "Combine series from several instant vectors.",
        "合并多个瞬时向量中的序列。",
      ),
    },
    "...vectors",
    "metricsql",
  );
  return Object.entries(groups).map(([name, methods]) => ({ name, methods }));
}
