//! Validate the supported RE2 subset without rewriting the stored matcher.
mod properties;
mod translate;
use super::ParseErrorKind::{self, Unsupported, Validation};
use regex_syntax::ast::{self, Ast};
type Result = std::result::Result<(), (ParseErrorKind, &'static str)>;

// A short reference can stand for a large literal. Charge each substitution
// before extending the scratch buffer during both parsing and edited builds.
pub(in crate::expression) fn append(
    pattern: &mut Vec<u8>,
    piece: &[u8],
    remaining: &mut usize,
) -> Result {
    *remaining = remaining.checked_sub(piece.len()).ok_or((
        ParseErrorKind::Limit,
        "concatenated regex values exceed max_output_bytes",
    ))?;
    pattern.extend_from_slice(piece);
    Ok(())
}

pub(in crate::expression) fn pattern_text(
    bytes: &[u8],
) -> std::result::Result<&str, (ParseErrorKind, &'static str)> {
    let pattern = std::str::from_utf8(bytes)
        .map_err(|_| (Validation, "invalid UTF-8 in MetricsQL regular expression"))?;
    // VM compiles ^(?:pattern)$. An open \Q would consume its closing
    // parenthesis. Check only complete VM patterns, after substitution.
    // PromQL can quote through the end of the original input.
    let mut rest = pattern;
    while let Some((_, escaped)) = rest.split_once('\\') {
        if let Some(literal) = escaped.strip_prefix('Q') {
            let Some((_, after)) = literal.split_once(r"\E") else {
                return Err((Validation, "unclosed RE2 quote in MetricsQL regex"));
            };
            rest = after;
        } else {
            // An escaped backslash cannot open a quote.
            let mut chars = escaped.chars();
            chars.next();
            rest = chars.as_str();
        }
    }
    Ok(pattern)
}

pub(in crate::expression) fn matches_empty(pattern: &str) -> super::super::Result<bool> {
    compile(pattern, true)
        .map(|re| re.is_match(""))
        .map_err(|(_, message, detail)| {
            format!(
                "invalid selector regex: {}",
                detail.as_deref().unwrap_or(message)
            )
        })
}

pub(in crate::expression) fn validate(pattern: &str) -> Result {
    compile(pattern, false)
        .map(|_| ())
        .map_err(|(kind, message, _)| (kind, message))
}

// The parser and empty-label checks must reject the same RE2 syntax,
// including nested counts that Rust's regex compiler would accept.
type CompileError = (ParseErrorKind, &'static str, Option<String>);

fn compile(pattern: &str, detailed: bool) -> std::result::Result<regex::Regex, CompileError> {
    let plain = |(kind, message)| (kind, message, None);
    let translated = translate::translate(pattern).map_err(plain)?;
    // A compiler diagnostic includes the scratch input and a caret.
    // It only describes the original matcher when no translation occurred.
    let diagnostic = |message, error: &dyn std::fmt::Display| {
        let detail = (detailed && pattern == translated.text).then(|| error.to_string());
        (Unsupported, message, detail)
    };
    let tree = ast::parse::Parser::new()
        .parse(&translated.text)
        .map_err(|e| diagnostic("matcher regex is outside the supported RE2 subset", &e))?;
    check(&tree, &translated.boundaries, 1).map_err(plain)?;
    regex::Regex::new(&translated.text).map_err(|e| {
        diagnostic(
            "matcher regex exceeds supported syntax or compilation limits",
            &e,
        )
    })
}

fn check(tree: &Ast, boundaries: &[usize], repetitions: u32) -> Result {
    match tree {
        Ast::Group(group) => check(&group.ast, boundaries, repetitions)?,
        Ast::Repetition(rep) => {
            use ast::{RepetitionKind::Range, RepetitionRange::*};
            let count = match rep.op.kind {
                // RE2 stops multiplying through a zero maximum. Check the
                // inner expression on its own. `{0,}` has no maximum.
                Range(Exactly(0) | Bounded(0, 0)) => 1,
                Range(Exactly(n) | AtLeast(n) | Bounded(_, n)) => {
                    repetitions.saturating_mul(n.max(1))
                }
                _ => repetitions,
            };
            if count > 1000 {
                return Err((Validation, "RE2 repeat count exceeds 1000"));
            }
            check(&rep.ast, boundaries, count)?;
            if matches!(*rep.ast, Ast::Repetition(_))
                && boundaries.binary_search(&rep.op.span.start.offset).is_err()
            {
                return Err((
                    Validation,
                    "RE2 does not allow consecutive repetition operators",
                ));
            }
        }
        Ast::Concat(value) => {
            for child in &value.asts {
                check(child, boundaries, repetitions)?;
            }
        }
        Ast::Alternation(value) => {
            for child in &value.asts {
                check(child, boundaries, repetitions)?;
            }
        }
        Ast::Literal(value) => literal(value)?,
        Ast::ClassBracketed(value) => match &value.kind {
            ast::ClassSet::Item(item) => class(item)?,
            _ => {
                return Err((
                    Unsupported,
                    "ambiguous bracketed regex classes are not supported",
                ))
            }
        },
        Ast::Assertion(value) => {
            use ast::AssertionKind::*;
            if !matches!(
                value.kind,
                StartLine | EndLine | StartText | EndText | WordBoundary | NotWordBoundary
            ) {
                return Err((
                    Unsupported,
                    "regex word boundary extension is not supported",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn literal(value: &ast::Literal) -> Result {
    use ast::{HexLiteralKind::*, LiteralKind::*};
    if matches!(
        value.kind,
        HexFixed(UnicodeShort | UnicodeLong) | HexBrace(UnicodeShort | UnicodeLong)
    ) {
        return Err((Validation, "RE2 Unicode escapes use \\x{...}"));
    }
    Ok(())
}

fn class(item: &ast::ClassSetItem) -> Result {
    use ast::ClassSetItem::*;
    match item {
        Literal(value) => literal(value)?,
        Range(value) => {
            literal(&value.start)?;
            literal(&value.end)?;
        }
        Union(value) => {
            for child in &value.items {
                class(child)?;
            }
        }
        Bracketed(_) => {
            return Err((
                Unsupported,
                "nested bracketed regex classes are not supported",
            ))
        }
        _ => {}
    }
    Ok(())
}

// Deferred substitutions run in the final validation pass. A parsed query
// spends its remaining parser work here. Edited graphs only have build limits.
pub(in crate::expression) struct Budget {
    bytes: usize,
    work: usize,
    pub(in crate::expression) kind: ParseErrorKind,
}

impl Budget {
    pub(in crate::expression) fn new(bytes: usize, work: usize) -> Self {
        Self {
            bytes,
            work,
            kind: Validation,
        }
    }

    pub(in crate::expression) fn charge(
        &mut self,
        bytes: usize,
        work: usize,
        message: &str,
    ) -> super::super::Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or_else(|| {
            self.kind = ParseErrorKind::Limit;
            message.to_owned()
        })?;
        self.work = self.work.checked_sub(work).ok_or_else(|| {
            self.kind = ParseErrorKind::Limit;
            "parse work limit exceeded".to_owned()
        })?;
        Ok(())
    }

    pub(in crate::expression) fn validate(&mut self, pattern: &str) -> super::super::Result<()> {
        validate(pattern).map_err(|(kind, message)| {
            self.kind = kind;
            message.to_owned()
        })
    }
}
