//! Query text enters the builder's existing immutable graph, never a raw node.
mod durations;
mod expressions;
mod lexer;
mod metricsql;
pub(super) use metricsql::vm_duration_literal;
pub(super) mod names;
mod numbers;
pub(super) use numbers::{extended_numeric, vm_seconds_spelling};
pub(super) mod regex;
mod selectors;
mod time;
mod with;

use super::{BuildOptions, Expr, Mode, Validation};
use lexer::{Token, Value};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseErrorKind {
    /// Invalid tokens, delimiters, or grammar.
    Syntax,
    /// The parsed shape violates a type, value, or enabled-feature constraint.
    Validation,
    /// A recognized expression requires a different query dialect.
    Dialect,
    /// This parser or the shared AST cannot yet represent the construct.
    Unsupported,
    /// A configured resource budget was exceeded or is invalid.
    Limit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub kind: ParseErrorKind,
    /// UTF-8 byte offsets in the original input, end exclusive.
    pub start: usize,
    pub end: usize,
    pub message: String,
}

impl ParseError {
    fn new(start: usize, end: usize, message: impl Into<String>) -> Self {
        Self::kind(ParseErrorKind::Syntax, start, end, message)
    }
    fn kind(kind: ParseErrorKind, start: usize, end: usize, message: impl Into<String>) -> Self {
        Self {
            kind,
            start,
            end,
            message: message.into(),
        }
    }
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at bytes {}..{}", self.message, self.start, self.end)
    }
}
impl std::error::Error for ParseError {}

#[derive(Clone, Copy, Debug)]
pub struct ParseOptions {
    /// Maximum UTF-8 input bytes; default 1 MiB, must be nonzero.
    pub max_input_bytes: usize,
    /// Maximum lexical tokens, excluding EOF; default 100,000, must be nonzero.
    pub max_tokens: usize,
    /// Recursive grammar depth, in 1..=128; AST rendering itself is iterative.
    pub max_depth: usize,
    /// Conservative construction/validation work units, not a time limit.
    pub max_work: usize,
    /// Output/node budgets and explicit Prometheus experimental-feature flags.
    pub build: BuildOptions,
}
impl ParseOptions {
    /// Check configuration before processing input. Bindings can distinguish
    /// invalid settings from a valid budget exceeded by a particular query.
    pub fn validate_limits(&self) -> Result<()> {
        if self.max_input_bytes == 0
            || self.max_tokens == 0
            || self.max_work == 0
            || !(1..=128).contains(&self.max_depth)
        {
            return Err(ParseError::kind(
                ParseErrorKind::Limit,
                0,
                0,
                "invalid parse limits (depth must be 1..128)",
            ));
        }
        Ok(())
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            max_input_bytes: 1024 * 1024,
            max_tokens: 100_000,
            max_depth: 64,
            max_work: 1_000_000,
            build: BuildOptions::default(),
        }
    }
}

impl Expr {
    /// Parse supported PromQL/MetricsQL into the graph used by `replace_at`.
    /// PromQL duration expressions are enabled by default, as in Prometheus 3.17.
    /// Formatting/comments are discarded; no raw-expression fallback is used.
    /// See `docs/query-parsing.md` for the supported subset and other limitations.
    pub fn parse(source: &str, mode: Mode) -> Result<Self> {
        Self::parse_with_options(source, mode, ParseOptions::default())
    }

    pub fn parse_with_options(source: &str, mode: Mode, options: ParseOptions) -> Result<Self> {
        Self::parse_checked(source, mode, options, Validation::Strict)
    }

    /// Read editable MetricsQL, deferring substitution capture, empty selector
    /// filter loss and ranking arity to strict builds. All input limits apply.
    pub fn parse_metricsql_source(source: &str, options: ParseOptions) -> Result<Self> {
        Self::parse_checked(source, Mode::MetricsQl, options, Validation::Source)
    }

    fn parse_checked(
        source: &str,
        mode: Mode,
        options: ParseOptions,
        validation: Validation,
    ) -> Result<Self> {
        let (expr, mut budget) = Self::parse_tree(source, mode, options, validation)?;
        super::render::emit(
            &expr,
            mode,
            options.build,
            validation,
            |_, _| Ok(()),
            &mut budget,
        )
        .map_err(|message| ParseError::kind(budget.kind, 0, source.len(), message))?;
        Ok(expr)
    }

    // Both strict parsing and diagnostics finish with the same renderer.
    // Never expose the intermediate tree before that validation pass.
    pub(super) fn parse_tree(
        source: &str,
        mode: Mode,
        options: ParseOptions,
        validation: Validation,
    ) -> Result<(Self, regex::Budget)> {
        options.validate_limits()?;
        if source.len() > options.max_input_bytes {
            return Err(ParseError::kind(
                ParseErrorKind::Limit,
                0,
                0,
                "input byte limit exceeded",
            ));
        }
        let mut parser = Parser {
            source,
            mode,
            tokens: &lexer::lex(source, options.max_tokens, mode)?,
            index: 0,
            options,
            validation,
            work: 0,
            bindings: Vec::new(),
            in_with: false,
            template_group: None,
            in_declaration: false,
            pattern_bytes: options.build.limits.max_output_bytes,
        };
        let expr = parser.expression(-1, 0)?;
        if !matches!(parser.current().value, Value::End) {
            return Err(parser.error(
                if mode == Mode::MetricsQl
                    && matches!(
                        parser.current().text().to_ascii_lowercase().as_str(),
                        "keep_metric_names" | "limit" | "prefix"
                    )
                {
                    ParseErrorKind::Unsupported
                } else {
                    ParseErrorKind::Syntax
                },
                "unexpected or unsupported trailing input",
            ));
        }
        let budget = regex::Budget::new(
            options.build.limits.max_output_bytes,
            options.max_work - parser.work,
        );
        Ok((expr, budget))
    }
}

type Result<T> = std::result::Result<T, ParseError>;
struct Parser<'a> {
    source: &'a str,
    mode: Mode,
    tokens: &'a [Token<'a>],
    index: usize,
    options: ParseOptions,
    validation: Validation,
    work: usize,
    // A variable occurrence shares its typed reference, never an expanded value.
    in_with: bool,
    template_group: Option<usize>,
    in_declaration: bool,
    bindings: Vec<(String, with::Binding)>,
    pattern_bytes: usize,
}

impl Parser<'_> {
    fn current(&self) -> &Token<'_> {
        &self.tokens[self.index]
    }
    fn error(&self, kind: ParseErrorKind, message: impl Into<String>) -> ParseError {
        ParseError::kind(kind, self.current().start, self.current().end, message)
    }
    fn is(&self, text: &str) -> bool {
        self.current().text().eq_ignore_ascii_case(text)
    }
    fn eat(&mut self, text: &str) -> bool {
        if self.is(text) {
            self.index += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, text: &str) -> Result<()> {
        if self.eat(text) {
            Ok(())
        } else {
            Err(self.error(ParseErrorKind::Syntax, format!("expected {text:?}")))
        }
    }
    fn charge(&mut self, amount: usize) -> Result<()> {
        self.work = self.work.saturating_add(amount);
        if self.work > self.options.max_work {
            Err(self.error(ParseErrorKind::Limit, "parse work limit exceeded"))
        } else {
            Ok(())
        }
    }
    fn apply(&mut self, start: usize, op: &str, a: &str, b: &str, args: &[Expr]) -> Result<Expr> {
        self.charge(
            1usize
                .saturating_add(a.len())
                .saturating_add(b.len())
                .saturating_add(args.len()),
        )?;
        // Keep the same conservative work budget for every modifier list,
        // including repetitions and pairwise matching/join overlap checks.
        if matches!(
            op,
            "by" | "without" | "on" | "ignoring" | "group_left" | "group_right"
        ) {
            let bytes = args
                .iter()
                .skip(1)
                .map(|a| a.complexity().output_bytes)
                .fold(0usize, usize::saturating_add);
            self.charge(args.len().saturating_mul(bytes))?;
        }
        let end = self.tokens[self.index.saturating_sub(1)].end.max(start);
        let expr = Expr::apply_with_mode(op, a, b, args, Some(self.mode))
            .map_err(|message| ParseError::kind(ParseErrorKind::Validation, start, end, message))?;
        self.checked_expr(start, end, expr)
    }

    fn checked_expr(&self, start: usize, end: usize, expr: Expr) -> Result<Expr> {
        if expr
            .0
            .required_mode
            .is_some_and(|required| required != self.mode)
        {
            return Err(ParseError::kind(
                ParseErrorKind::Dialect,
                start,
                end,
                if self.mode == Mode::PromQl {
                    "expression requires MetricsQL"
                } else {
                    "expression requires PromQL"
                },
            ));
        }
        let complexity = expr.complexity_for(self.mode);
        if complexity.expanded_nodes > self.options.build.limits.max_expanded_nodes
            || complexity.output_bytes > self.options.build.limits.max_output_bytes
        {
            return Err(ParseError::kind(
                ParseErrorKind::Limit,
                start,
                end,
                "parsed expression exceeds build limits",
            ));
        }
        Ok(expr)
    }
}
