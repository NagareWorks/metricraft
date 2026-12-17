//! Validate the supported RE2 subset without rewriting the stored matcher.
mod translate;
use super::ParseErrorKind::{self, Unsupported, Validation};
use regex_syntax::ast::{self, Ast};
type Result = std::result::Result<(), (ParseErrorKind, &'static str)>;

// A short reference can stand for a large literal. Charge each substitution
// before extending the scratch buffer during both parsing and edited builds.
pub(in crate::expression) fn append(
    pattern: &mut String,
    piece: &str,
    remaining: &mut usize,
) -> Result {
    *remaining = remaining.checked_sub(piece.len()).ok_or((
        ParseErrorKind::Limit,
        "concatenated regex values exceed max_output_bytes",
    ))?;
    pattern.push_str(piece);
    Ok(())
}

pub(in crate::expression) fn matches_empty(pattern: &str) -> super::super::Result<bool> {
    let translated = translate::translate(pattern)
        .map_err(|(_, message)| format!("invalid selector regex: {message}"))?;
    let re =
        regex::Regex::new(&translated.text).map_err(|e| format!("invalid selector regex: {e}"))?;
    Ok(re.is_match(""))
}

pub(in crate::expression) fn validate(pattern: &str) -> Result {
    let translated = translate::translate(pattern)?;
    let tree = ast::parse::Parser::new()
        .parse(&translated.text)
        .map_err(|_| {
            (
                Unsupported,
                "matcher regex is outside the supported RE2 subset",
            )
        })?;
    check(&tree, &translated.boundaries, 1)?;
    regex::Regex::new(&translated.text).map_err(|_| {
        (
            Unsupported,
            "matcher regex exceeds supported syntax or compilation limits",
        )
    })?;
    Ok(())
}

fn check(tree: &Ast, boundaries: &[usize], repetitions: u32) -> Result {
    match tree {
        Ast::Flags(value) => flags(&value.flags)?,
        Ast::Group(group) => {
            if let ast::GroupKind::CaptureName { name, .. } = &group.kind {
                if !name
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return Err((
                        Validation,
                        "RE2 capture names only accept ASCII letters, digits and underscores",
                    ));
                }
            }
            if let Some(value) = group.flags() {
                flags(value)?;
            }
            check(&group.ast, boundaries, repetitions)?;
        }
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
        Ast::ClassUnicode(value) => unicode(value)?,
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

fn flags(value: &ast::Flags) -> Result {
    use ast::{Flag::*, FlagsItemKind::*};
    if value
        .items
        .iter()
        .any(|item| matches!(item.kind, Flag(Unicode | CRLF | IgnoreWhitespace)))
    {
        return Err((Validation, "RE2 only supports i, m, s and U flags"));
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

fn unicode(value: &ast::ClassUnicode) -> Result {
    use ast::ClassUnicodeKind::*;
    let name = match &value.kind {
        OneLetter(c) => c.to_string(),
        Named(name) => name.clone(),
        _ => String::new(),
    };
    if ![
        "C", "Cc", "Cf", "Co", "Cs", "L", "LC", "Ll", "Lm", "Lo", "Lt", "Lu", "M", "Mc", "Me",
        "Mn", "N", "Nd", "Nl", "No", "P", "Pc", "Pd", "Pe", "Pf", "Pi", "Po", "Ps", "S", "Sc",
        "Sk", "Sm", "So", "Z", "Zl", "Zp", "Zs",
    ]
    .contains(&name.as_str())
    {
        return Err((
            Unsupported,
            "Unicode regex properties beyond general categories are not supported yet",
        ));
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
        Unicode(value) => unicode(value)?,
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
