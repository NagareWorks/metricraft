//! Occurrence-based edits: clone handles on the ancestor path, never whole trees.
use super::{templates::Template, BuildOptions, Expr, Extra, Kind, Mode, Result, Validation};
use std::sync::Arc;

impl Expr {
    pub fn node_kind(&self) -> &'static str {
        super::diagnostics::name(&self.0.kind)
    }

    pub fn value_type(&self) -> &'static str {
        match self.0.ty {
            super::Type::Scalar => "scalar",
            super::Type::String => "string",
            super::Type::Instant => "instant",
            super::Type::Range => "range",
            super::Type::Tuple => "tuple",
        }
    }

    /// Ordered expression children, sharing their existing Arc allocations.
    /// Selectors and literals are leaves. Metadata (labels/durations) is not a child.
    /// WITH children are binding values in declaration order, followed by its body.
    pub fn children(&self) -> Vec<Self> {
        match &self.0.kind {
            Kind::Template(t) => t.children().into_iter().cloned().collect(),
            Kind::Extra(e) => e.children().into_iter().cloned().collect(),
            Kind::Call(_, c) | Kind::Aggregate(_, c, ..) | Kind::Tuple(c) => c.clone(),
            Kind::Binary(b) => {
                let mut children = vec![b.lhs.clone(), b.rhs.clone()];
                children.extend(b.prefix_expr().cloned());
                children
            }
            Kind::Subquery {
                child,
                window,
                step,
                ..
            } => {
                let mut out = vec![child.clone()];
                out.extend(
                    [window, step]
                        .into_iter()
                        .filter_map(|v| v.reference())
                        .cloned(),
                );
                out
            }
            Kind::Range(c, _)
            | Kind::Unary(_, c)
            | Kind::Parenthesized(c)
            | Kind::KeepNames(c)
            | Kind::Offset(c, _)
            | Kind::At(c, _) => vec![c.clone()],
            _ => Vec::new(),
        }
    }

    /// Read one occurrence. An empty path returns this expression's shared handle.
    pub fn at_path(&self, path: &[usize]) -> Result<Self> {
        if path.len() > 1024 {
            return Err("AST path exceeds 1024 steps".into());
        }
        let mut node = self.clone();
        for &index in path {
            node = node
                .children()
                .get(index)
                .ok_or("AST child index out of range")?
                .clone();
        }
        Ok(node)
    }

    /// Pointer identity, useful for checking persistent sharing (not semantic equality).
    pub fn shares_node(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Replace exactly one occurrence and validate the resulting root in `mode`.
    /// Non-root replacements preserve value type. No-op edits retain root identity.
    /// Construction rechecks ancestors; final rendering rechecks scopes and dialect.
    pub fn replace_at(
        &self,
        path: &[usize],
        replacement: &Self,
        mode: Mode,
        options: BuildOptions,
    ) -> Result<Self> {
        self.edit(path, replacement, mode, options, Validation::Strict)
    }

    /// Edit a MetricsQL source occurrence. This never relaxes a subsequent build.
    pub fn replace_metricsql_source_at(
        &self,
        path: &[usize],
        replacement: &Self,
        options: BuildOptions,
    ) -> Result<Self> {
        self.edit(
            path,
            replacement,
            Mode::MetricsQl,
            options,
            Validation::Source,
        )
    }

    fn edit(
        &self,
        path: &[usize],
        replacement: &Self,
        mode: Mode,
        options: BuildOptions,
        validation: Validation,
    ) -> Result<Self> {
        if path.len() > 1024 {
            return Err("AST path exceeds 1024 steps".into());
        }
        let mut parents = Vec::with_capacity(path.len());
        let mut current = self.clone();
        for &index in path {
            let child = current
                .children()
                .get(index)
                .ok_or("AST child index out of range")?
                .clone();
            parents.push((current, index));
            current = child;
        }
        if !path.is_empty() && current.0.ty != replacement.0.ty {
            return Err("replacement must preserve the selected node's value type".into());
        }
        let mut result = replacement.clone();
        if current.shares_node(replacement) {
            result = self.clone();
        } else {
            if replacement.0.ty == super::Type::Tuple {
                if let Some((parent, index)) = parents.last() {
                    parent.check_tuple_edit(*index, replacement)?;
                }
            }
            for (parent, index) in parents.into_iter().rev() {
                if let Kind::Template(Template::Definition(signature, _)) = &parent.0.kind {
                    // Reject oversized bodies using cached costs before
                    // inspecting dependencies, even for edits deep inside one.
                    super::render::checked_complexity(&result, mode, options.limits)?;
                    // A literal edit preserves every forwarded call shape.
                    if signature.forwarded()
                        && matches!(
                            (&current.0.kind, &replacement.0.kind),
                            (Kind::Number(_), Kind::Number(_)) | (Kind::String(_), Kind::String(_))
                        )
                    {
                        result = signature.define(result);
                        continue;
                    }
                }
                result = parent.rebuild_child(index, result, validation)?;
            }
        }
        match validation {
            Validation::Strict => result.build_with_options(mode, options)?,
            Validation::Source => result.render_metricsql_source(options)?,
        };
        Ok(result)
    }

    // A builder tuple with one item renders as grouping. It is legal
    // for a rollup name or a scalar comparison list, never as a union.
    fn check_tuple_edit(&self, index: usize, replacement: &Self) -> Result<()> {
        let Some(item) = replacement.singleton_tuple() else {
            return Ok(());
        };
        let allowed = match (&self.0.kind, index) {
            (Kind::Call(name, _), 0) => name.eq_ignore_ascii_case("aggr_over_time"),
            (Kind::Binary(b), 1) => {
                super::operators::scalar_tuple_match(&b.op, &b.rhs)
                    && super::operators::scalar_tuple_match(&b.op, item)
            }
            _ => false,
        };
        if !allowed {
            return Err("a single parenthesized item is not a series union".into());
        }
        Ok(())
    }

    fn rebuild_child(
        &self,
        index: usize,
        replacement: Self,
        validation: Validation,
    ) -> Result<Self> {
        let mut children = self.children();
        *children
            .get_mut(index)
            .ok_or("AST child index out of range")? = replacement;
        let syntax_mode = self.0.required_mode.unwrap_or(Mode::PromQl);
        self.rebuild_children(children, validation, syntax_mode)
    }

    pub(super) fn rebuild_children(
        &self,
        mut children: Vec<Expr>,
        validation: Validation,
        syntax_mode: Mode,
    ) -> Result<Self> {
        let apply = |op, a, b| Self::apply(op, a, b, &children);
        let unary = |op, a, b| Self::apply_with_mode(op, a, b, &children[..1], Some(syntax_mode));
        match &self.0.kind {
            // The portable constructor stores VM's argument order internally,
            // with no VM-only requirement. Revalidate through that constructor.
            Kind::Call(name, _)
                if name == "histogram_quantiles" && self.0.required_mode.is_none() =>
            {
                apply("histogram_quantiles_auto", "", "")
            }
            Kind::Call(name, _) => {
                Self::apply_with_mode("call", name, "", &children, Some(syntax_mode))
            }
            Kind::Tuple(_) if self.0.ty == super::Type::Instant => {
                Self::apply_with_mode("series_tuple", "", "", &children, Some(syntax_mode))
            }
            Kind::Tuple(_) => apply("tuple", "", ""),
            Kind::Aggregate(name, _, grouping, without) => {
                let mut expr = if validation == Validation::Source
                    && super::aggregation::deferred_rank(name, &children)
                {
                    Self::new(
                        Kind::Aggregate(name.clone(), children, None, false),
                        super::Type::Instant,
                        Some(Mode::MetricsQl),
                    )
                } else {
                    Self::apply_with_mode(name, "", "", &children, Some(syntax_mode))?
                };
                if let Some(labels) = grouping {
                    let mut args = vec![expr];
                    for label in labels {
                        args.push(label.expr()?);
                    }
                    expr = Self::apply_with_mode(
                        if *without { "without" } else { "by" },
                        "",
                        "",
                        &args,
                        Some(syntax_mode),
                    )?;
                }
                Ok(expr)
            }
            Kind::Binary(binary) => {
                let mut expr =
                    Self::apply_with_mode(&binary.op, "", "", &children[..2], Some(syntax_mode))?;
                if binary.return_bool {
                    expr = Self::apply("bool", "", "", &[expr])?;
                }
                for (name, labels) in [binary.matching.as_deref(), binary.grouping.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    let all = name.starts_with("group_")
                        && binary.extra.as_ref().is_some_and(|e| e.copy_all);
                    let mut args = vec![expr];
                    if !all {
                        for label in labels {
                            args.push(label.expr()?);
                        }
                    }
                    let op = if all {
                        format!("{name}_all")
                    } else {
                        name.clone()
                    };
                    let prefix = binary
                        .extra
                        .as_ref()
                        .and_then(|e| match &e.prefix {
                            Some(super::JoinPrefix::Literal(s)) => Some(s.as_str()),
                            _ => None,
                        })
                        .unwrap_or("");
                    expr = Self::apply_with_mode(&op, prefix, "", &args, Some(syntax_mode))?;
                }
                if let Some(prefix) = children.get(2) {
                    expr = Self::apply("join_prefix", "", "", &[expr, prefix.clone()])?;
                }
                if let Some(extra) = &binary.extra {
                    for (op, value) in extra.fills() {
                        if let Some(value) = value {
                            expr = Self::apply_with_mode(
                                op,
                                "",
                                "",
                                &[expr, Self::apply("number", &value.to_string(), "", &[])?],
                                Some(syntax_mode),
                            )?;
                        }
                    }
                }
                Ok(expr)
            }
            Kind::Range(_, window) => unary("range", window, ""),
            Kind::Subquery {
                window,
                step,
                direct,
                ..
            } => {
                let mut args = children[1..].iter();
                let mut update = |value: &super::syntax::Interval| {
                    if value.reference().is_some() {
                        super::syntax::Interval::Binding(
                            args.next().expect("subquery binding").clone(),
                        )
                    } else {
                        value.clone()
                    }
                };
                let direct = *direct && super::syntax::direct_target(&children[0]);
                super::syntax::subquery(
                    &children[0],
                    update(window),
                    update(step),
                    direct,
                    syntax_mode,
                )
            }
            Kind::Offset(_, offset) => unary("offset", offset, ""),
            Kind::At(_, time) => unary("at", time.strip_suffix("()").unwrap_or(time), ""),
            Kind::Parenthesized(_) => unary("parenthesize", "", ""),
            Kind::Unary(sign, _) => unary(if sign == "-" { "negate" } else { "positive" }, "", ""),
            Kind::KeepNames(previous) => {
                if previous.template_suffix_target() != children[0].template_suffix_target() {
                    return Err("keep_metric_names cannot switch between a WITH template and a native operation".into());
                }
                unary("keep_metric_names", "", "")
            }
            Kind::Extra(extra) => match extra {
                Extra::Selectors(..) => apply("selector_or", "", ""),
                Extra::BoundSelector(..) => {
                    super::syntax::bound_selector(&children[0], &children[1])
                }
                Extra::FilterRef(..) => super::syntax::filter_ref(&children[0], &children[1]),
                Extra::Matcher(_, label, op, _, _, super::syntax::MatcherMode::Bound) => {
                    super::syntax::bound_matcher(label, op, &children)
                }
                Extra::Matcher(.., super::syntax::MatcherMode::AlternativeName(conditional)) => {
                    super::syntax::alternative_name(&children, *conditional)
                }
                Extra::Matcher(_, label, op, ..) => apply("match_expr", label, op),
                Extra::BoundRange(..) => {
                    super::syntax::bound_time(&children[0], &children[1], false)
                }
                Extra::BoundOffset(..) => {
                    super::syntax::bound_time(&children[0], &children[1], true)
                }
                Extra::Range(..) => apply("range_expr", "", ""),
                Extra::Subquery(..) => apply("subquery_expr", "", ""),
                Extra::Offset(_, _, rule) => Self::apply_with_mode(
                    "offset_expr",
                    "",
                    "",
                    &children,
                    (*rule == super::literals::DurationRule::ParsedOffset).then_some(Mode::PromQl),
                ),
                Extra::At(..) => {
                    Self::apply_with_mode("at_expr", "", "", &children, Some(syntax_mode))
                }
                Extra::Duration(_) | Extra::TemplateNumber(..) => {
                    Err("literal has no expression children".into())
                }
                Extra::Suffix(_, name) => unary(name, "", ""),
                Extra::Limit(_, limit) => super::syntax::aggregate_limit(&children[0], *limit),
            },
            Kind::Template(template) => match template {
                Template::Reference(name, _, kind) => {
                    Ok(kind.clone().reference(name, children, self.0.ty))
                }
                Template::Definition(signature, _) => signature.redefine(children[0].clone()),
                Template::With(bindings, _) => {
                    let body = children.pop().unwrap();
                    let values = bindings
                        .iter()
                        .zip(children)
                        .map(|((name, _), value)| (name.clone(), value))
                        .collect();
                    Ok(Template::bind(values, body))
                }
            },
            _ => Err("leaf nodes have no expression children".into()),
        }
    }
}
