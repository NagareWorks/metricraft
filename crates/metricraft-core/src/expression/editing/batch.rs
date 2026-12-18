//! Ordered, disjoint occurrence edits. Keep only the open ancestor chain.
use super::{BuildOptions, Expr, Extra, Kind, Mode, Result, Template, Validation};
use crate::expression::{render::checked_complexity, Type};

struct Frame {
    original: Expr,
    children: Vec<Expr>,
    changed: bool,
    literals_only: bool,
}

impl Frame {
    fn open(original: &Expr, remaining: &mut usize) -> Result<Self> {
        // Every opened slot survives in the result, even if its subtree shrinks
        // to a single leaf. A WITH definition renders its body without a wrapper.
        // Check variable fan-out before allocating or cloning any child handles.
        let error = "batch reconstruction exceeds max_expanded_nodes";
        let width = match &original.0.kind {
            Kind::Call(_, args)
            | Kind::Aggregate(_, args, ..)
            | Kind::Tuple(args)
            | Kind::Extra(Extra::Selectors(args, ..))
            | Kind::Template(Template::Reference(_, args, _)) => args.len(),
            Kind::Template(Template::With(bindings, _)) => bindings.len().saturating_add(1),
            _ => 0, // All remaining forms have at most three children.
        };
        if width > *remaining {
            return Err(error.into());
        }
        let children = original.children();
        if !matches!(original.0.kind, Kind::Template(Template::Definition(..))) {
            *remaining = remaining.checked_sub(children.len()).ok_or(error)?;
        }
        Ok(Self {
            original: original.clone(),
            children,
            changed: false,
            literals_only: true,
        })
    }

    fn set(&mut self, index: usize, value: Expr, literal: bool) {
        self.changed = true;
        self.literals_only &= literal;
        self.children[index] = value;
    }

    // Charge retained text before rebuilding a changed ancestor. Repeated
    // occurrences can otherwise copy a large WITH name or modifier list on
    // every path. Do not charge old child text: an edit may remove all of it.
    fn charge_metadata(&self, remaining: &mut usize) -> Result<()> {
        let mut charge = |text: &str| -> Result<()> {
            *remaining = remaining
                .checked_sub(text.len())
                .ok_or("batch reconstruction exceeds max_output_bytes")?;
            Ok(())
        };
        match &self.original.0.kind {
            Kind::Template(Template::With(bindings, _)) => {
                for (name, _) in bindings {
                    charge(name)?;
                }
            }
            Kind::Template(Template::Definition(signature, _)) => {
                // Redefining a polymorphic body can allocate new per-parameter
                // type and dependency vectors even when names remain shared.
                for parameter in signature.parameters() {
                    charge(parameter)?;
                }
            }
            Kind::Aggregate(name, _, labels, _) => {
                charge(name)?;
                for label in labels.iter().flatten() {
                    charge(label.as_str())?;
                }
            }
            Kind::Binary(binary) => {
                for modifier in [&binary.matching, &binary.grouping].into_iter().flatten() {
                    for label in &modifier.1 {
                        charge(label.as_str())?;
                    }
                }
                if let Some(crate::expression::JoinPrefix::Literal(prefix)) =
                    binary.extra.as_ref().and_then(|e| e.prefix.as_ref())
                {
                    charge(prefix)?;
                }
            }
            Kind::Subquery { window, step, .. } => {
                for interval in [window, step] {
                    if interval.reference().is_none() {
                        charge(interval.as_str())?;
                    }
                }
            }
            Kind::Call(text, _)
            | Kind::Template(Template::Reference(text, ..))
            | Kind::Extra(Extra::Matcher(_, text, ..))
            | Kind::Range(_, text)
            | Kind::Offset(_, text)
            | Kind::At(_, text) => charge(text)?,
            _ => {}
        }
        Ok(())
    }

    fn finish(self, mode: Mode, options: BuildOptions, validation: Validation) -> Result<Expr> {
        if let Kind::Template(Template::Definition(signature, _)) = &self.original.0.kind {
            // Check cached costs before examining signature dependencies.
            checked_complexity(&self.children[0], mode, options.limits)?;
            if signature.forwarded() && self.literals_only {
                return Ok(signature.define(self.children.into_iter().next().unwrap()));
            }
        }
        let syntax = self.original.0.required_mode.unwrap_or(Mode::PromQl);
        self.original
            .rebuild_children(self.children, validation, syntax)
    }
}

impl Expr {
    /// Apply disjoint paths in lexicographic order, validating the final root once.
    /// Every path refers to the original tree. Empty input still checks the root.
    pub fn replace_many(
        &self,
        edits: &[(&[usize], &Self)],
        mode: Mode,
        options: BuildOptions,
    ) -> Result<Self> {
        self.edit_many(edits, mode, options, Validation::Strict, true)
    }

    /// Source-mode batch. Both batch APIs require explicit WITH references.
    pub fn replace_metricsql_source_many(
        &self,
        edits: &[(&[usize], &Self)],
        options: BuildOptions,
    ) -> Result<Self> {
        self.edit_many(edits, Mode::MetricsQl, options, Validation::Source, true)
    }

    pub(super) fn edit_many(
        &self,
        edits: &[(&[usize], &Self)],
        mode: Mode,
        options: BuildOptions,
        validation: Validation,
        explicit_references: bool,
    ) -> Result<Self> {
        let mut remaining = if explicit_references {
            options.limits.max_expanded_nodes.saturating_sub(1)
        } else {
            usize::MAX
        };
        let mut metadata_bytes = options.limits.max_output_bytes;
        let mut stack: Vec<Frame> = Vec::new();
        let mut root = self.clone();
        let mut previous: &[usize] = &[];
        // After the final edit, close all open ancestors. No recursion, including
        // on the longest allowed path. A shared child in two slots is two occurrences.
        for next in edits.iter().copied().map(Some).chain([None]) {
            let keep = if let Some((path, _)) = next {
                if path.len() > 1024 {
                    return Err("AST path exceeds 1024 steps".into());
                }
                if !previous.is_empty() && (path <= previous || path.starts_with(previous)) {
                    return Err("AST edits need ordered, disjoint paths".into());
                }
                previous
                    .iter()
                    .zip(path)
                    .take_while(|(a, b)| a == b)
                    .count()
                    + 1
            } else {
                0
            };
            while stack.len() > keep {
                let frame = stack.pop().unwrap();
                if !frame.changed {
                    continue;
                }
                if explicit_references {
                    frame.charge_metadata(&mut metadata_bytes)?;
                }
                let literal = frame.literals_only;
                let revised = frame.finish(mode, options, validation)?;
                let depth = stack.len();
                if let Some(parent) = stack.last_mut() {
                    parent.set(previous[depth - 1], revised, literal);
                } else {
                    root = revised;
                }
            }
            let Some((path, replacement)) = next else {
                break;
            };
            if path.is_empty() {
                if edits.len() != 1 {
                    return Err("AST edits need ordered, disjoint paths".into());
                }
                root = replacement.clone();
                break;
            }
            while stack.len() < path.len() {
                let original = if let Some(parent) = stack.last() {
                    parent
                        .children
                        .get(path[stack.len() - 1])
                        .ok_or("AST child index out of range")?
                } else {
                    self
                };
                stack.push(Frame::open(original, &mut remaining)?);
            }
            let parent = stack.last_mut().unwrap();
            let index = path[path.len() - 1];
            let current = parent
                .children
                .get(index)
                .ok_or("AST child index out of range")?;
            if current.0.ty != replacement.0.ty {
                return Err("replacement must preserve the selected node's value type".into());
            }
            if !current.shares_node(replacement) {
                if replacement.0.ty == Type::Tuple {
                    parent.original.check_tuple_edit(index, replacement)?;
                }
                let literal = matches!(
                    (&current.0.kind, &replacement.0.kind),
                    (Kind::Number(_), Kind::Number(_)) | (Kind::String(_), Kind::String(_))
                );
                parent.set(index, replacement.clone(), literal);
            }
            previous = path;
        }
        if explicit_references {
            crate::expression::render::validate_rewrite(&root, mode, options, validation)?;
        } else {
            match validation {
                Validation::Strict => root.build_with_options(mode, options)?,
                Validation::Source => root.render_metricsql_source(options)?,
            };
        }
        Ok(root)
    }
}
