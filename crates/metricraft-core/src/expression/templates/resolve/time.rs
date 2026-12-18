use crate::expression::{
    syntax::{self, Interval},
    Expr, Extra, Kind, Mode, Result,
};

fn text(resolver: &mut super::Resolver, value: &Expr) -> Result<String> {
    match &value.0.kind {
        Kind::Extra(Extra::Duration(text) | Extra::TemplateNumber(text, _)) => {
            resolver.charge(text.len())?;
            Ok(text.clone())
        }
        Kind::Number(n) if n.is_finite() && !n.is_sign_negative() => Ok(n.to_string()),
        _ => Err("expected a literal duration".into()),
    }
}

pub(super) fn substitute(
    resolver: &mut super::Resolver,
    expr: &Expr,
    args: &[Expr],
) -> Result<Option<Expr>> {
    match &expr.0.kind {
        Kind::Extra(Extra::BoundRange(..) | Extra::BoundOffset(..)) => {
            let offset = matches!(&expr.0.kind, Kind::Extra(Extra::BoundOffset(..)));
            let op = if offset { "offset" } else { "range" };
            Expr::apply_with_mode(
                op,
                &text(resolver, &args[1])?,
                "",
                &args[..1],
                Some(Mode::MetricsQl),
            )
            .map(Some)
        }
        Kind::Subquery {
            window,
            step,
            direct,
            ..
        } if args.len() > 1 => {
            let mut parts = args[1..].iter();
            let mut fill = |interval: &Interval| -> Result<Interval> {
                if interval.reference().is_some() {
                    Ok(Interval::Literal(text(
                        resolver,
                        parts.next().ok_or("missing duration")?,
                    )?))
                } else {
                    resolver.charge(interval.as_str().len())?;
                    Ok(interval.clone())
                }
            };
            syntax::subquery(
                &args[0],
                fill(window)?,
                fill(step)?,
                *direct && syntax::direct_target(&args[0]),
                Mode::MetricsQl,
            )
            .map(Some)
        }
        _ => {
            resolver.charge(literal_cost(expr))?;
            Ok(None)
        }
    }
}

// Rebuilding a time modifier copies its literal fields even if its
// child is the only expression that changed.
pub(super) fn literal_cost(expr: &Expr) -> usize {
    match &expr.0.kind {
        Kind::Subquery { window, step, .. } => window.as_str().len() + step.as_str().len(),
        Kind::Range(_, window) | Kind::Offset(_, window) | Kind::At(_, window) => window.len(),
        _ => 0,
    }
}

pub(super) fn preserve_rollup(expr: &Expr, args: &mut [Expr]) -> Result<()> {
    let prev = match &expr.0.kind {
        Kind::At(child, _)
        | Kind::Offset(child, _)
        | Kind::Extra(Extra::At(child, _) | Extra::BoundOffset(child, _)) => child,
        _ => return Ok(()),
    };
    let rollup = |e: &Expr| {
        matches!(
            &e.0.kind,
            Kind::Offset(..)
                | Kind::Range(..)
                | Kind::At(..)
                | Kind::Subquery { .. }
                | Kind::Extra(Extra::At(..) | Extra::BoundRange(..) | Extra::BoundOffset(..))
        )
    };
    if !rollup(prev) && rollup(&args[0]) {
        args[0] = Expr::apply_with_mode("parenthesize", "", "", &args[..1], Some(Mode::MetricsQl))?;
    }
    Ok(())
}
