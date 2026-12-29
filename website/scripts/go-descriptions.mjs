// Each key is an exported Go identifier, optionally qualified by its receiver
// or constant type. English summaries normally come from the Go doc comment.
export const categories = {
  construction:
    "Builder Metric Number String Builder.Build Query Query.Build Query.Close Dialect Dialect.PromQL Dialect.MetricsQL Options Options.Compile Parse Options.Parse",
  selectors: "Selector Builder.Match",
  aggregation: "Aggregate Builder.Sum Builder.By Builder.Without",
  operators:
    "Builder.Binary Builder.Add Builder.Div Builder.GT Builder.Bool Builder.Negate Builder.On Builder.Ignoring Builder.GroupLeft Builder.GroupRight Builder.Fill",
  time: "Builder.Range Builder.Subquery Builder.Offset Builder.At",
  rollups: "Builder.Rate",
  functions: "Call",
  templates: "Binding Ref TemplateCall Builder.With Query.Resolve",
  diagnostics:
    "RuleFile RuleGroup Rule InspectRules Options.InspectRules RuleEdit RuleChange RulePreview PreviewRules Options.PreviewRules Diagnostic Diagnose Options.Diagnose Query.Diagnose Query.Find Filter ValueType ValueType.Instant ValueType.RangeVector ValueType.Scalar ValueType.Text Path Query.At Query.SharesNode Edit Query.ReplaceAt Query.ReplaceMany Query.Rewrite ParseError ParseError.Error ErrorKind ErrorKind.Syntax ErrorKind.Validation ErrorKind.DialectError ErrorKind.Unsupported ErrorKind.Limit ErrorKind.Other ErrClosed",
};

export const purpose = {
  RuleEdit: "按原文件下标指定一次替换。查询句柄仍归调用方所有。",
  RuleChange: "一条实际变更。前后文本均为 YAML 解码值。",
  RulePreview: "完整候选文件及按原文顺序排列的差异，无需关闭句柄。",
  PreviewRules: "用默认限制预览整批修改，不写文件。",
  "Options.PreviewRules": "按指定方言和限制重新解析候选文件及已改的表达式。失败时返回零值和错误。未修改的查询仍可能有错。",
  RuleFile: "一份 YAML 文档的快照。用从零开始的组和规则下标区分重名项。",
  RuleGroup: "规则组，保留查询有误的规则。",
  Rule: "告警规则或记录规则。诊断位置相对解码后的 Expr 计算，无需关闭句柄。",
  InspectRules: "用默认限制逐条检查传入的 YAML。文件名仅用于标识，SDK 不会读取磁盘。",
  "Options.InspectRules": "按配置的方言、功能开关及单条查询限制检查规则。文件结构错误返回 error，查询错误保留在对应规则中。",
  Builder:
    "不可变的构建计划。每次链式调用都只增加一条指令，编译时一次性交给 Rust 校验。",
  Metric: "选择指定指标。可继续用 Match 添加标签条件。",
  Selector: "从空选择器开始，用 Match 添加标签条件。",
  Number: "构建标量字面量。",
  String: "构建字符串字面量。传入的内容按普通文本处理。",
  Call: "按查询语言的参数顺序调用函数。PromQL 的 histogram_quantiles 先传向量，再传标签和分位点。",
  Aggregate: "构建聚合表达式。带参数的聚合先传参数，再传输入向量。",
  "Builder.Match": "添加标签匹配条件，支持 =、!=、=~ 和 !~。",
  "Builder.Range": "选择回看窗口内的样本。",
  "Builder.Subquery":
    "在指定窗口内按步长重复计算表达式。步长留空时使用服务器默认值。",
  "Builder.Offset": "将取样时间偏移指定时长。",
  "Builder.At": "将求值时间固定在 Unix 秒数、查询起点或终点。",
  "Builder.Rate": "用范围向量计算计数器的每秒平均增长速率。",
  "Builder.Sum": "对序列求和，可配合 By 或 Without 分组。",
  "Builder.By": "按指定标签分组，保留这些标签。",
  "Builder.Without": "从分组维度中排除指定标签。",
  "Builder.On": "只用指定的标签匹配左右两侧的向量。",
  "Builder.Ignoring": "匹配向量时忽略指定标签。",
  "Builder.GroupLeft": "允许多对一匹配，并从右侧带入指定标签。",
  "Builder.GroupRight": "允许一对多匹配，并从左侧带入指定标签。",
  "Builder.Bool": "将比较结果转换为 0 或 1。",
  "Builder.Fill": "为二元运算两侧缺失的样本指定填充值。",
  "Builder.Negate": "对每个样本取相反数。",
  "Builder.Binary": "用指定的二元运算符连接两个表达式。",
  "Builder.Add": "将两个表达式相加。",
  "Builder.Div": "将当前表达式除以右侧表达式。",
  "Builder.GT": "按大于条件筛选样本。",
  Binding:
    "定义 WITH 变量或模板。Parameters 为 nil 表示变量，非 nil 的空切片表示零参数模板。",
  ValueType: [
    "Specify the expected type of a WITH reference or filter occurrences by value type.",
    "指定引用的预期类型，或限定查找结果的值类型。",
  ],
  "ValueType.Instant": ["An instant vector.", "瞬时向量。"],
  "ValueType.RangeVector": ["A range vector.", "范围向量。"],
  "ValueType.Scalar": ["A scalar number.", "数值标量。"],
  "ValueType.Text": ["A string value.", "字符串。"],
  Ref: "引用当前作用域中的 WITH 变量或模板参数。",
  TemplateCall: "按名称调用当前作用域中的模板。",
  "Builder.With": "为当前表达式添加一组 WITH 定义。",
  Edit: "记录原始查询中的一个位置及其替换表达式。",
  "Query.ReplaceMany":
    "按原始位置批量替换，只重建受影响的祖先节点。路径需有序且互不重叠，失败时输入保持不变。",
  Filter:
    "按节点属性精确匹配。空字段不限，Within 限定搜索范围，返回路径仍从根开始。",
  "Query.Find":
    "按前序遍历返回每个匹配位置。共享节点出现多次时分别记录，受 MaxWork 和 MaxExpandedNodes 限制。",
  "Query.Rewrite":
    "替换首个匹配项或所有最外层匹配项。没有匹配时也返回独立句柄。",
  "Query.Resolve": "展开 MetricsQL 查询中的 WITH 定义。",
  "Query.Close":
    "释放查询。可重复调用，后续操作返回 ErrClosed。已取得根节点的操作可以完成，最后一个操作负责释放资源。",
  "Options.Parse":
    "按指定方言、特性和资源限制解析 UTF-8 文本。嵌入的空字节不会截断输入。",
  "Query.Build": "按原方言校验并返回规范化的查询文本。",
  "Builder.Build": "按指定方言的默认设置生成查询文本，自动释放临时句柄。",
  "Options.Compile": "校验整个构建计划，返回查询句柄并缓存首次渲染结果。",
  "Query.At": "获取指定路径的子树，返回独立句柄。",
  "Query.SharesNode": "判断两个句柄是否指向同一个原生节点。",
  "Query.ReplaceAt":
    "替换一处子树，复用其他分支。按原查询的方言、特性和限制校验新根节点。",
  Dialect: "选择解析、校验和渲染查询时使用的语言。",
  "Dialect.PromQL": [
    "Use PromQL. This is the zero value.",
    "使用 PromQL，也是 Dialect 的零值。",
  ],
  "Dialect.MetricsQL": [
    "Use MetricsQL for VictoriaMetrics.",
    "使用 VictoriaMetrics 的 MetricsQL。",
  ],
  Options: "配置随新查询保存。零值使用 PromQL、默认资源限制，关闭可选特性。",
  ErrorKind: "标识原生解析器拒绝输入的原因。",
  "ErrorKind.Syntax": ["Invalid query syntax.", "查询语法错误。"],
  "ErrorKind.Validation": [
    "The expression failed validation.",
    "表达式未通过校验。",
  ],
  "ErrorKind.DialectError": [
    "The selected dialect does not accept this construct.",
    "当前方言不支持该语法。",
  ],
  "ErrorKind.Unsupported": [
    "The parser does not implement this construct.",
    "解析器尚未实现该语法。",
  ],
  "ErrorKind.Limit": ["A resource limit was exceeded.", "超出资源限制。"],
  "ErrorKind.Other": ["An unclassified parser error.", "其他解析错误。"],
  ParseError:
    "定位输入文本中的错误。Start 和 End 为 UTF-8 字节偏移，包含起点，不含终点。",
  "ParseError.Error": [
    "Return the parser diagnostic message.",
    "返回解析错误消息。",
  ],
  ErrClosed: "查询为 nil、尚未初始化或已经关闭时返回的错误。",
  Query:
    "不可变原生表达式的句柄。副本共享生命周期，派生查询独立持有资源。读取和 Close 可以并发执行。",
  Diagnostic: "一条查询错误或警告。位置由原树路径或原文的 UTF-8 字节范围表示，结果在查询关闭后仍可读取。",
  Diagnose: "按指定方言检查已保存的查询，使用默认限制。语法错误作为诊断结果返回。",
  "Options.Diagnose": "按所选方言、限制和功能开关检查查询。参数无效时返回 Go 错误。",
  "Query.Diagnose": "按创建时的方言检查当前表达式树。关闭查询后调用会返回 ErrClosed。",
  Parse: "按指定方言解析保存的查询，使用默认限制并关闭可选特性。",
  Path: "从根节点开始，按从零计数的子节点索引逐层定位。空路径指向根节点。",
};

export const params = {
  "RuleEdit.Group": ["Original zero-based group index.", "从零开始的原规则组下标。"],
  "RuleEdit.Rule": ["Original zero-based position within the group.", "从零开始的组内原规则下标。"],
  "RuleEdit.Replacement": ["Live query borrowed for this call. A closed query returns ErrClosed.", "调用期间借用的查询，已关闭时返回 ErrClosed。"],
  "RuleChange.Group": ["Original group index.", "原规则组下标。"],
  "RuleChange.Rule": ["Original rule index in that group.", "原组内规则下标。"],
  "RuleChange.Kind": ["alert or record.", "alert 表示告警，record 表示记录。"],
  "RuleChange.Name": ["Alert name or recorded metric.", "告警名或记录的指标名。"],
  "RuleChange.Before": ["Original decoded expression.", "原表达式的解码文本。"],
  "RuleChange.After": ["Expression decoded from the reparsed file.", "从重新解析的候选文件中解码出的表达式。"],
  "RulePreview.Source": ["Complete candidate YAML.", "完整候选 YAML。"],
  "RulePreview.Changes": ["Changes in source order. Equivalent edits are omitted.", "按原文顺序列出的变更，省略等价替换。"],
  "PreviewRules.edits": ["Up to 100,000 distinct positions, in any order. Invalid targets or replacements fail the batch.", "最多 100,000 个不同目标，顺序不限。目标或替换无效时整批失败。"],
  "Options.PreviewRules.edits": ["Up to 100,000 distinct positions, in any order. Invalid targets or replacements fail the batch.", "最多 100,000 个不同目标，顺序不限。目标或替换无效时整批失败。"],
  filename: ["File label. No file is opened.", "文件标识，不会打开文件。"],
  source: ["One YAML document, up to 8 MiB and 100,000 events. Reports over 32 MiB return an error.", "一份完整的 YAML 文档，最多 8 MiB 和 100,000 个解析事件。报告超过 32 MiB 时返回错误。"],
  "RuleFile.Path": ["File label supplied by the caller.", "调用方提供的文件标识。"],
  "RuleFile.Groups": ["Groups in source order.", "按原文顺序排列的分组。"],
  "RuleGroup.Name": ["Group name decoded from YAML.", "从 YAML 解码出的组名。"],
  "RuleGroup.Rules": ["Rules in source order, including invalid expressions.", "按原文顺序排列的规则，包含查询有误的规则。"],
  "Rule.Kind": ["alert or record.", "alert 表示告警，record 表示记录。"],
  "Rule.Name": ["Alert name or recorded metric.", "告警名或记录的指标名。"],
  "Rule.Expr": ["Query text decoded from YAML.", "YAML 解码后的查询文本。"],
  "Rule.Diagnostics": ["Findings for Expr. Empty when no issues were found.", "这条表达式的诊断结果。未发现问题时为空。"],
  "Metric.name": [
    "Metric name, e.g. http_requests_total.",
    "指标名，例如 http_requests_total。",
  ],
  n: ["Scalar value.", "标量数值。"],
  "String.value": ["Literal text to escape.", "需要转义的字面文本。"],
  "Call.name": ["Function name, e.g. clamp_min.", "函数名，例如 clamp_min。"],
  "Aggregate.name": ["Aggregation name, e.g. topk.", "聚合名，例如 topk。"],
  args: [
    "Pass the operands in query-language order.",
    "按查询语言中的顺序传入各个参数。",
  ],
  label: ["Label to match.", "要匹配的标签名。"],
  "Builder.Match.op": ["One of =, !=, =~ or !~.", "使用 =、!=、=~ 或 !~。"],
  "Builder.Match.value": [
    "A literal label value or a regular expression.",
    "标签值或正则表达式。",
  ],
  window: ["Lookback duration, e.g. 5m.", "回看时长，例如 5m。"],
  resolution: [
    "Step duration. Pass an empty string for the server default.",
    "求值步长。传空字符串时使用服务器默认值。",
  ],
  duration: ["Offset duration, e.g. 1h.", "偏移时长，例如 1h。"],
  time: [
    'Unix seconds as text, "start" or "end".',
    '以字符串传入 Unix 秒数、"start" 或 "end"。',
  ],
  labels: ["Label names as separate arguments.", "逐个传入标签名。"],
  "Builder.Fill.value": ["Numeric fill expression.", "用于填充的数值表达式。"],
  "Builder.Binary.op": [
    "Binary operator such as +, != or unless. The dialect is checked at build time.",
    "二元运算符，例如 +、!= 或 unless。构建时会校验方言。",
  ],
  right: ["Right operand.", "右侧表达式。"],
  name: ["Name in the current WITH scope.", "当前 WITH 作用域中的名称。"],
  typ: [
    "Expected value type, e.g. mc.Instant.",
    "预期的值类型，例如 mc.Instant。",
  ],
  bindings: [
    "Variables or templates visible in this expression.",
    "当前表达式中可见的变量或模板。",
  ],
  edits: [
    "Sorted edits against the original expression. Paths cannot repeat or overlap.",
    "按原表达式的路径排序，不允许重复或重叠。",
  ],
  f: [
    "Exact matching criteria and optional subtree.",
    "精确匹配条件和可选的搜索子树。",
  ],
  replacement: [
    "Open query to insert at each selected path.",
    "要放到匹配位置的有效查询句柄。",
  ],
  all: [
    "Use true for all outermost matches, false for the first.",
    "true 替换所有最外层匹配项，false 只替换首个。",
  ],
  text: ["Complete query in UTF-8.", "完整的 UTF-8 查询文本。"],
  dialect: ["mc.PromQL or mc.MetricsQL.", "mc.PromQL 或 mc.MetricsQL。"],
  builder: ["Complete immutable build plan.", "完整的不可变构建计划。"],
  path: [
    "Zero-based child indexes from the root.",
    "从根开始的子节点索引，从 0 计数。",
  ],
  other: ["Another open query.", "另一个有效查询句柄。"],
  "Query.ReplaceAt.value": [
    "Open replacement query.",
    "用于替换的有效查询句柄。",
  ],
  "Binding.Name": ["Name visible inside WITH.", "WITH 中可见的名称。"],
  Parameters: [
    "Use nil for a variable or a slice of parameter names for a template.",
    "变量用 nil，模板用参数名切片。",
  ],
  Body: ["Expression bound to the name.", "绑定到该名称的表达式。"],
  "Diagnostic.Code": ["Stable identifier for programmatic checks.", "适合程序判断的稳定标识。"],
  "Diagnostic.Severity": ["error or warning.", "error 表示错误，warning 表示警告。"],
  "Diagnostic.Reason": ["Explanation for the reader. Use Code for comparisons.", "面向读者的说明。程序判断请使用 Code。"],
  "Diagnostic.Path": ["Pass to Query.At. Empty selects the root. Nil when Span is present.", "传给 Query.At 定位节点。空路径表示根，有 Span 时为 nil。"],
  "Diagnostic.Span": ["Start and exclusive end in UTF-8 bytes. Nil for AST paths.", "原文字节起点和不含在内的终点。使用 AST 路径时为 nil。"],
  Path: ["Original occurrence path.", "原查询中的位置。"],
  Value: ["Open replacement query.", "用于替换的有效查询句柄。"],
  "Filter.Kind": [
    "Node kind, e.g. selector or binary.",
    "节点种类，例如 selector 或 binary。",
  ],
  ValueType: [
    "Match an expression value type, e.g. mc.Instant.",
    "按表达式值类型匹配，例如 mc.Instant。",
  ],
  "Filter.Name": [
    "Node name, e.g. a metric or function name.",
    "节点名称，例如指标名或函数名。",
  ],
  Within: [
    "Search this subtree. An empty path searches from the root.",
    "在这棵子树中查找。空路径从根节点开始。",
  ],
  Dialect: [
    "Query language. Defaults to mc.PromQL.",
    "查询语言，默认 mc.PromQL。",
  ],
  ExperimentalFunctions: [
    "Enable experimental functions supported by the server.",
    "启用服务器支持的实验性函数。",
  ],
  BinaryFillModifiers: [
    "Enable PromQL binary fill modifiers.",
    "启用 PromQL 二元运算的填充修饰符。",
  ],
  MaxInputBytes: [
    "Maximum UTF-8 input size in bytes.",
    "输入的 UTF-8 字节数上限。",
  ],
  MaxTokens: ["Maximum number of parsed tokens.", "解析时的词元数上限。"],
  MaxDepth: ["Maximum nesting depth during parsing.", "解析时的嵌套深度上限。"],
  MaxWork: [
    "Work budget for parsing, search and edits.",
    "解析、搜索和编辑操作的工作量上限。",
  ],
  MaxOutputBytes: ["Maximum rendered size in bytes.", "渲染结果的字节数上限。"],
  MaxExpandedNodes: [
    "Maximum expanded node count, including repeated occurrences.",
    "展开后的节点数上限，重复出现的节点分别计数。",
  ],
  "ParseError.Kind": ["Error classification.", "错误类别。"],
  Start: ["First byte of the highlighted span.", "错误范围的起始字节位置。"],
  End: [
    "First byte after the highlighted span.",
    "错误范围结束后的第一个字节位置。",
  ],
  Message: ["Human-readable diagnostic.", "可读的错误说明。"],
};
