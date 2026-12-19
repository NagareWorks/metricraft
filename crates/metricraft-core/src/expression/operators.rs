//! Pure unary/binary operations and mutually exclusive matching modifiers.
use super::{comparison, labels, set_operator, Binary, Expr, JoinPrefix, Kind, Mode, Result, Type};
use std::sync::Arc;

pub(super) fn is_name(op: &str) -> bool {
    matches!(
        op,
        "parenthesize"
            | "between"
            | "negate"
            | "positive"
            | "+"
            | "-"
            | "*"
            | "/"
            | "%"
            | "^"
            | "atan2"
            | "bitand"
            | "bitor"
            | "bitxor"
            | "default"
            | "if"
            | "ifnot"
            | "=="
            | "!="
            | ">"
            | "<"
            | ">="
            | "<="
            | "and"
            | "or"
            | "unless"
            | "</"
            | ">/"
            | "bool"
            | "on"
            | "ignoring"
            | "group_left"
            | "group_right"
            | "group_left_all"
            | "group_right_all"
            | "join_prefix"
            | "fill"
            | "fill_left"
            | "fill_right"
    )
}

pub(super) fn scalar_tuple_match(op: &str, rhs: &Expr) -> bool {
    matches!(op, "==" | "!=")
        && matches!(&rhs.0.kind, Kind::Tuple(v) if v.iter().all(|x| x.0.ty == Type::Scalar))
}

impl Binary {
    pub(super) fn concatenation(&self) -> bool {
        self.op == "+" && self.lhs.0.ty == Type::String && self.rhs.0.ty == Type::String
    }

    pub(super) fn modified(&self) -> bool {
        self.matching.is_some() || self.grouping.is_some() || self.extra.is_some()
    }
}

pub(super) fn apply(op: &str, a: &str, args: &[Expr], parsed: Option<Mode>) -> Result<Expr> {
    let arity = |n| {
        if args.len() == n {
            Ok(())
        } else {
            Err(format!("{op} expects {n} expressions"))
        }
    };
    match op {
        "parenthesize" => {
            arity(1)?;
            Ok(Expr::new(
                Kind::Parenthesized(args[0].clone()),
                args[0].0.ty,
                None,
            ))
        }
        "between" => {
            arity(3)?;
            let (Kind::Number(minimum), Kind::Number(maximum)) = (&args[1].0.kind, &args[2].0.kind)
            else {
                return Err("between requires literal numeric bounds".into());
            };
            if args[0].0.ty != Type::Instant
                || !minimum.is_finite()
                || !maximum.is_finite()
                || minimum > maximum
            {
                return Err("between requires an instant vector and minimum <= maximum".into());
            }
            let lower = Expr::apply(">=", "", "", &args[..2])?;
            Expr::apply("<=", "", "", &[lower, args[2].clone()])
        }
        "negate" | "positive" => {
            arity(1)?;
            if !args[0].0.ty.series_input(parsed) {
                return Err("unary operands must be scalar or instant vector".into());
            }
            let convert = matches!(args[0].0.ty, Type::Range | Type::String | Type::Tuple);
            Ok(Expr::new(
                Kind::Unary(
                    if op == "negate" { "-" } else { "+" }.into(),
                    args[0].clone(),
                ),
                if convert { Type::Instant } else { args[0].0.ty },
                convert.then_some(Mode::MetricsQl),
            ))
        }
        "+" if args.len() == 2 && args.iter().all(|a| a.0.ty == Type::String) => Ok(Expr::new(
            Kind::Binary(Binary {
                strings: super::render::StringEdges::join(&args[0], &args[1], false),
                op: "+".into(),
                lhs: args[0].clone(),
                rhs: args[1].clone(),
                return_bool: false,
                matching: None,
                grouping: None,
                extra: None,
            }),
            Type::String,
            Some(Mode::MetricsQl),
        )),
        "+" | "-" | "*" | "/" | "%" | "^" | "atan2" | "bitand" | "bitor" | "bitxor" | "default"
        | "if" | "ifnot" | "==" | "!=" | ">" | "<" | ">=" | "<=" | "and" | "or" | "unless"
        | "</" | ">/" => {
            arity(2)?;
            let tuple_match = scalar_tuple_match(op, &args[1]);
            if args
                .iter()
                .enumerate()
                .any(|(i, e)| !(e.0.ty.series_input(parsed) || i == 1 && tuple_match))
            {
                return Err("binary operands must be scalar or instant vector".into());
            }
            let vm_only = matches!(op, "default" | "if" | "ifnot")
                || tuple_match
                || args
                    .iter()
                    .any(|e| matches!(e.0.ty, Type::Range | Type::String | Type::Tuple))
                || set_operator(op) && args.iter().any(|e| e.0.ty != Type::Instant);
            let bitwise = matches!(op, "bitand" | "bitor" | "bitxor");
            if bitwise && vm_only {
                return Err("bitwise operators require scalar or instant vector operands".into());
            }
            let trim = matches!(op, "</" | ">/");
            if trim && (args[0].0.ty != Type::Instant || vm_only) {
                return Err("histogram trim requires a vector on the left".into());
            }
            // VM folds a comparison between two strings to a number.
            let ty = if args.iter().all(|e| e.0.ty == Type::Scalar)
                || comparison(op) && args.iter().all(|e| e.0.ty == Type::String)
            {
                Type::Scalar
            } else {
                Type::Instant
            };
            Ok(Expr::new(
                Kind::Binary(Binary {
                    strings: Default::default(),
                    op: op.into(),
                    lhs: args[0].clone(),
                    rhs: args[1].clone(),
                    return_bool: false,
                    matching: None,
                    grouping: None,
                    extra: None,
                }),
                ty,
                if vm_only {
                    Some(Mode::MetricsQl)
                } else if trim || bitwise {
                    Some(Mode::PromQl)
                } else {
                    None
                },
            ))
        }
        "join_prefix" => {
            arity(2)?;
            let Kind::Binary(source) = &args[0].0.kind else {
                return Err("prefix requires a binary join".into());
            };
            if source.grouping.is_none()
                || source.matching.is_none()
                || args[1].0.ty != Type::String
                || args[0].0.required_mode == Some(Mode::PromQl)
            {
                return Err("prefix requires a MetricsQL join and a string".into());
            }
            let mut binary = source.clone();
            let mut extra = source.extra.as_deref().cloned().unwrap_or_default();
            if extra.prefix.is_some() {
                return Err("join prefix is already set".into());
            }
            extra.prefix = Some(JoinPrefix::Expression(args[1].clone()));
            binary.extra = Some(Arc::new(extra));
            Ok(Expr::new(
                Kind::Binary(binary),
                args[0].0.ty,
                Some(Mode::MetricsQl),
            ))
        }
        "bool" | "on" | "ignoring" | "group_left" | "group_right" | "group_left_all"
        | "group_right_all" | "fill" | "fill_left" | "fill_right" => {
            if args.is_empty() {
                return Err("binary modifier requires an expression".into());
            }
            let Kind::Binary(binary) = &args[0].0.kind else {
                return Err("modifier requires a binary expression".into());
            };
            let mut binary = binary.clone();
            if binary.concatenation() {
                binary.strings = super::render::StringEdges::join(&binary.lhs, &binary.rhs, true);
            }
            let all = matches!(op, "group_left_all" | "group_right_all");
            let fill = matches!(op, "fill" | "fill_left" | "fill_right");
            // The builder has historically made fill PromQL-only. Preserve
            // that default while letting bindings select MetricsQL explicitly.
            let fill_mode = match (parsed, a) {
                (Some(mode), _) => mode,
                (None, "metricsql") => Mode::MetricsQl,
                (None, "" | "promql") => Mode::PromQl,
                _ if fill => return Err("unknown fill dialect".into()),
                _ => Mode::PromQl,
            };
            let mut required = args[0].0.required_mode;
            if all || fill {
                let mode = if all { Mode::MetricsQl } else { fill_mode };
                if required.is_some_and(|m| m != mode) {
                    return Err("conflicting dialect modifiers".into());
                }
                required = Some(mode);
            }
            if op == "bool" {
                arity(1)?;
                if !comparison(&binary.op) {
                    return Err("bool requires a comparison".into());
                }
                binary.return_bool = true;
            } else {
                if binary.lhs.0.ty != Type::Instant || binary.rhs.0.ty != Type::Instant {
                    if required == Some(Mode::PromQl)
                        || !binary.lhs.0.ty.series_input(parsed)
                        || !(binary.rhs.0.ty.series_input(parsed)
                            || fill
                                && fill_mode == Mode::MetricsQl
                                && scalar_tuple_match(&binary.op, &binary.rhs))
                    {
                        return Err("vector matching requires two instant vectors".into());
                    }
                    required = Some(Mode::MetricsQl);
                }
                if fill {
                    arity(2)?;
                    if set_operator(&binary.op)
                        || matches!(binary.op.as_str(), "default" | "if" | "ifnot")
                    {
                        return Err("fill is not supported on set operators".into());
                    }
                    let Kind::Number(n) = args[1].0.kind else {
                        return Err("fill value must be a numeric literal".into());
                    };
                    let mut extra = binary.extra.as_deref().cloned().unwrap_or_default();
                    extra.vm_fill_both = fill_mode == Mode::MetricsQl && op == "fill";
                    if op != "fill_right" {
                        if extra.fill_left.is_some() {
                            return Err("left fill is already set".into());
                        }
                        extra.fill_left = Some(n);
                    }
                    if op != "fill_left" {
                        if extra.fill_right.is_some() {
                            return Err("right fill is already set".into());
                        }
                        extra.fill_right = Some(n);
                    }
                    binary.extra = Some(Arc::new(extra));
                    return Ok(Expr::new(Kind::Binary(binary), args[0].0.ty, required));
                }
                let labels = if all {
                    arity(1)?;
                    vec![super::ModifierLabel::Literal("*".into())]
                } else {
                    labels(&args[1..], parsed)?
                };
                if matches!(op, "on" | "ignoring") {
                    if binary.matching.is_some() {
                        return Err("vector matching is already set".into());
                    }
                    binary.matching = Some(Arc::new((op.into(), labels)));
                } else {
                    if set_operator(&binary.op)
                        || matches!(binary.op.as_str(), "default" | "if" | "ifnot")
                    {
                        return Err("grouping requires arithmetic or comparison".into());
                    }
                    if binary.grouping.is_some() {
                        return Err("grouping is already set".into());
                    }
                    binary.grouping = Some(Arc::new((op.trim_end_matches("_all").into(), labels)));
                    if all {
                        let mut extra = binary.extra.as_deref().cloned().unwrap_or_default();
                        extra.copy_all = true;
                        if !a.is_empty() {
                            extra.prefix = Some(JoinPrefix::Literal(a.into()));
                        }
                        binary.extra = Some(Arc::new(extra));
                    }
                }
                if let (Some((name, matching)), Some((_, grouping))) =
                    (binary.matching.as_deref(), binary.grouping.as_deref())
                {
                    if name == "on"
                        && matching
                            .iter()
                            .any(|x| grouping.iter().any(|y| x.overlaps(y)))
                    {
                        // VM skips matching labels when copying tags from the
                        // one-side. PromQL and new builder calls forbid overlap.
                        if parsed != Some(Mode::MetricsQl) || required == Some(Mode::PromQl) {
                            return Err("on and group labels must not overlap".into());
                        }
                        required = Some(Mode::MetricsQl);
                    }
                }
            }
            Ok(Expr::new(Kind::Binary(binary), args[0].0.ty, required))
        }
        _ => Err(format!("unknown operator {op}")),
    }
}
