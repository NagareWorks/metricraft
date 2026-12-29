//! Stream the envelope and leave unrelated fields in the source buffer.
use super::{Group, Result, Rule, RuleKind};
use saphyr_parser::{Event, Parser, ScalarStyle, Span, StrInput};
use std::{borrow::Cow, collections::BTreeSet, ops::Range};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;

struct Reader<'a> {
    events: Parser<'a, StrInput<'a>>,
    remaining: usize,
    source: &'a str,
    character: usize,
    byte: usize,
}

pub(super) fn groups(source: &str) -> Result<Vec<Group<'_>>> {
    if source.len() > MAX_BYTES || source.contains('\0') {
        return Err("rule YAML exceeds 8 MiB or contains NUL".into());
    }
    let mut reader = Reader {
        events: Parser::new_from_str(source),
        remaining: 100_000,
        source,
        character: 0,
        byte: 0,
    };
    if !matches!(reader.next()?.0, Event::StreamStart)
        || !matches!(reader.next()?.0, Event::DocumentStart(_))
    {
        return Err("expected a rule document".into());
    }
    let mut groups = None;
    reader.mapping(|key, r| {
        if key == "groups" {
            groups = Some(r.sequence(Reader::group)?);
        } else {
            r.skip()?;
        }
        Ok(())
    })?;
    if !matches!(reader.next()?.0, Event::DocumentEnd)
        || !matches!(reader.next()?.0, Event::StreamEnd)
    {
        return Err("expected a single YAML document".into());
    }
    groups.ok_or_else(|| "missing groups".into())
}

impl<'a> Reader<'a> {
    fn group(&mut self) -> Result<Group<'a>> {
        let (mut name, mut rules) = (None, None);
        self.mapping(|key, r| {
            match key {
                "type" => {
                    if r.scalar()?.0 != "prometheus" {
                        return Err("unsupported rule group type".into());
                    }
                }
                "name" => name = Some(r.scalar()?.0),
                "rules" => rules = Some(r.sequence(Self::rule)?),
                _ => r.skip()?,
            }
            Ok(())
        })?;
        Ok(Group {
            name: name.ok_or("missing group name")?,
            rules: rules.ok_or("missing rules")?,
        })
    }

    fn rule(&mut self) -> Result<Rule<'a>> {
        let (mut identity, mut expr) = (None, None);
        self.mapping(|key, r| {
            match key {
                "alert" | "record" => {
                    if identity.is_some() {
                        return Err("expected exactly one of alert or record".into());
                    }
                    let kind = if key == "alert" {
                        RuleKind::Alert
                    } else {
                        RuleKind::Record
                    };
                    identity = Some((kind, r.scalar()?.0));
                }
                "expr" => {
                    let (value, style, span) = r.scalar()?;
                    let start = r.offset(span.start.index())?;
                    let end = r.offset(span.end.index())?;
                    expr = Some((value, style, content(&r.source[start..end], start, style)?));
                }
                _ => r.skip()?,
            }
            Ok(())
        })?;
        let (kind, name) = identity.ok_or("missing alert or record")?;
        let (expr, style, range) = expr.ok_or("missing expr")?;
        Ok(Rule {
            kind,
            name,
            expr,
            style,
            range,
        })
    }

    // YAML markers count characters. Advance once across the file in source order.
    fn offset(&mut self, target: usize) -> Result<usize> {
        let delta = target
            .checked_sub(self.character)
            .ok_or("overlapping YAML spans")?;
        let mut chars = self.source[self.byte..].chars();
        if delta > 0 {
            chars.nth(delta - 1).ok_or("invalid YAML span")?;
        }
        self.character = target;
        self.byte = self.source.len() - chars.as_str().len();
        Ok(self.byte)
    }

    fn raw(&mut self) -> Result<(Event<'a>, Span)> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("YAML event limit exceeded")?;
        self.events
            .next()
            .ok_or("unexpected end of YAML")?
            .map_err(|e| e.to_string())
    }

    fn next(&mut self) -> Result<(Event<'a>, Span)> {
        let item = self.raw()?;
        match item.0 {
            Event::Scalar(_, _, 0, None)
            | Event::MappingStart(0, None)
            | Event::SequenceStart(0, None) => Ok(item),
            Event::Alias(_)
            | Event::Scalar(..)
            | Event::MappingStart(..)
            | Event::SequenceStart(..) => {
                Err("YAML aliases, anchors and tags are unsupported".into())
            }
            _ => Ok(item),
        }
    }

    fn scalar(&mut self) -> Result<(Cow<'a, str>, ScalarStyle, Span)> {
        let (event, span) = self.next()?;
        let Event::Scalar(value, style, _, _) = event else {
            return Err("expected a scalar".into());
        };
        if value.trim().is_empty()
            || (style == ScalarStyle::Plain && (value == "~" || value.eq_ignore_ascii_case("null")))
        {
            return Err("expected a nonempty scalar".into());
        }
        Ok((value, style, span))
    }

    fn mapping(&mut self, mut field: impl FnMut(&str, &mut Self) -> Result<()>) -> Result<()> {
        if !matches!(self.next()?.0, Event::MappingStart(..)) {
            return Err("expected a mapping".into());
        }
        let mut keys = BTreeSet::new();
        loop {
            match self.next()?.0 {
                Event::MappingEnd => return Ok(()),
                Event::Scalar(key, ..) => {
                    if key == "<<" || keys.contains(&key) {
                        return Err(format!("duplicate or merge key {key}"));
                    }
                    field(&key, self).map_err(|e| format!("{key}: {e}"))?;
                    keys.insert(key);
                }
                _ => return Err("expected a scalar key".into()),
            }
        }
    }

    fn sequence<T>(&mut self, item: fn(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        if !matches!(self.next()?.0, Event::SequenceStart(..)) {
            return Err("expected a sequence".into());
        }
        let mut items = Vec::new();
        while !matches!(
            self.events.peek().transpose().map_err(|e| e.to_string())?,
            Some((Event::SequenceEnd, _))
        ) {
            items.push(item(self).map_err(|e| format!("[{}]: {e}", items.len()))?);
        }
        self.next()?;
        Ok(items)
    }

    fn skip(&mut self) -> Result<()> {
        let mut depth = 0;
        loop {
            match self.raw()?.0 {
                Event::Scalar(..) | Event::Alias(_) => {}
                Event::MappingStart(..) | Event::SequenceStart(..) => depth += 1,
                Event::MappingEnd | Event::SequenceEnd => depth -= 1,
                _ => return Err("expected a field value".into()),
            }
            if depth == 0 {
                return Ok(());
            }
        }
    }
}

// Quoted spans may include an inline comment. Block spans may include
// indentation on the following line. Keep both outside the replacement.
fn content(raw: &str, start: usize, style: ScalarStyle) -> Result<Range<usize>> {
    use ScalarStyle::*;
    let bad = "invalid YAML expression span";
    match style {
        Literal | Folded => {
            let (header, body) = raw.split_once(['\r', '\n']).ok_or(bad)?;
            let whitespace = [' ', '\t', '\r', '\n'];
            let text = body.trim_matches(whitespace);
            if text.is_empty() || !header.starts_with(['>', '|']) {
                return Err(bad.into());
            }
            let end = raw.trim_end_matches(whitespace).len();
            Ok(start + end - text.len()..start + end)
        }
        SingleQuoted | DoubleQuoted => {
            let quote = if style == SingleQuoted { '\'' } else { '"' };
            let mut chars = raw.char_indices().peekable();
            if chars.next() != Some((0, quote)) {
                return Err(bad.into());
            }
            while let Some((i, c)) = chars.next() {
                if quote == '"' && c == '\\' {
                    chars.next();
                } else if c == quote {
                    if quote == '\'' && chars.next_if(|(_, c)| *c == quote).is_some() {
                        continue;
                    }
                    return Ok(start..start + i + 1);
                }
            }
            Err(bad.into())
        }
        Plain => Ok(start..start + raw.len()),
    }
}
