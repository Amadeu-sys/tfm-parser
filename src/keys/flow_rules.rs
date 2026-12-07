//! Provenance-based fallbacks for key relationships.

use indexmap::IndexMap;
use serde_json::json;
use std::collections::HashSet;

use super::casting::{field_at, has_member, slot_names};
use super::components::unique_class;
use super::dataflow::{Expr, Flow, Value};
use super::widgets::all_methods;
use super::{Extractor, RuleResult};
use crate::abc::Instance;

pub fn flow_rules(e: &mut Extractor<'_, '_>) -> RuleResult {
    let mut flow = Flow::new(e.index);
    let existing: HashSet<String> = e.result.values.keys().cloned().collect();
    let utility = e.unique("shaman_handler_class_name");
    let utility = unique_class(e, utility.as_deref());
    if let Some(utility) = utility {
        if e.unique("jump_caller_method").is_none() {
            jump(e, &mut flow, utility, &existing)?;
        }
        if e.unique("mouse_speed").is_none() {
            mouse_speed(e, &mut flow, utility, &existing)?;
        }
    }
    let body = e.unique("physics_body_class_name");
    if let Some(body) = unique_class(e, body.as_deref()) {
        inertia(e, &mut flow, body, &existing)?;
    }
    let casting = e.unique("casting_class_name");
    if let Some(casting) = unique_class(e, casting.as_deref())
        && e.unique("casting_duration").is_none()
    {
        casting_duration(e, &mut flow, casting, &existing)?;
    }
    e.result.flow.push(json!({
        "abc": e.block,
        "methods": flow.cache.len(),
        "complete": flow.cache.values().filter(|report| report.complete).count(),
        "unsupported": flow.cache.iter().filter(|(_, report)| !report.complete)
            .map(|((_, mid), report)| json!({"method": mid, "reason": report.error})).collect::<Vec<_>>(),
    }));
    Ok(())
}

fn jump(
    e: &mut Extractor<'_, '_>,
    flow: &mut Flow<'_, '_>,
    utility: &Instance,
    existing: &HashSet<String>,
) -> RuleResult {
    let methods = all_methods(e, utility)?;
    let mut zero = HashSet::new();
    for (_, name, method) in &methods {
        if method.params.is_empty() && e.name(method.returns)? == "void" {
            zero.insert(name.clone());
        }
    }
    let owner = Value::class(e.name(utility.name)?);
    let argument = Value::argument(1);
    for (mid, _, method) in methods {
        if e.params(method)? != ["int"] || !e.index.bodies.contains_key(&mid) {
            continue;
        }
        let mut calls_zero = false;
        for op in e
            .code(mid)?
            .iter()
            .filter(|op| matches!(op.name, "callproperty" | "callpropvoid"))
        {
            if e.member(op)?.is_some_and(|name| zero.contains(&name)) {
                calls_zero = true;
                break;
            }
        }
        if !calls_zero {
            continue;
        }
        let report = flow.analyze(e, utility, mid);
        if !report.complete {
            continue;
        }
        for call in &report.calls {
            let Some(name) = &call.member else { continue };
            if call.receiver != owner || !zero.contains(name) || !call.args.is_empty() {
                continue;
            }
            for fact in &call.facts {
                let Expr::Binary("equals", left, right) = fact.expr() else {
                    continue;
                };
                if ((left == &argument && flow.constant(e, right)?.equals_i64(38))
                    || (right == &argument && flow.constant(e, left)?.equals_i64(38)))
                    && !existing.contains("jump_caller_method")
                {
                    e.emit("jump_caller_method", name.clone(), utility, mid, "dataflow: UP equality dominates zero-argument utility call; operand order and local copies are independent", &[call.offset])?;
                }
            }
        }
    }
    Ok(())
}

fn mouse_speed(
    e: &mut Extractor<'_, '_>,
    flow: &mut Flow<'_, '_>,
    utility: &Instance,
    existing: &HashSet<String>,
) -> RuleResult {
    let (Some(info), Some(singleton)) = (
        e.unique("mouse_info_class_name"),
        e.unique("mouse_info_instance"),
    ) else {
        return Ok(());
    };
    let Some(info) = unique_class(e, info.as_str()) else {
        return Ok(());
    };
    let receiver = Value::read(Value::class(e.name(info.name)?), singleton);
    let fields = e.fields(info)?;
    let movement = [
        e.unique("change_player_speed1"),
        e.unique("change_player_speed2"),
    ];
    for (mid, name, _) in all_methods(e, utility)? {
        if !movement.iter().flatten().any(|value| value == &name)
            || !e.index.bodies.contains_key(&mid)
        {
            continue;
        }
        let report = flow.analyze(e, utility, mid);
        if !report.complete {
            continue;
        }
        for write in &report.writes {
            let mut pending = vec![&write.value];
            let mut seen = HashSet::new();
            while let Some(node) = pending.pop() {
                if !seen.insert(node) {
                    continue;
                }
                match node.expr() {
                    Expr::Binary(operator, left, right) => {
                        if *operator == "multiply" {
                            for mut operand in [left, right] {
                                while let Expr::Unary("convert_d" | "coerce_d", inner) =
                                    operand.expr()
                                {
                                    operand = inner;
                                }
                                if let Expr::Read(owner, field) = operand.expr()
                                    && owner == &receiver
                                    && field_at(&fields, Some(field)) == Some("Number")
                                    && !existing.contains("mouse_speed")
                                {
                                    e.emit("mouse_speed", field.clone(), utility, mid, "dataflow: identified native movement writes a product of the verified mouse-info singleton Number field; operand order, local copies and numeric conversions are resolved", &[write.offset])?;
                                }
                            }
                        }
                        pending.extend([left, right]);
                    }
                    Expr::Read(owner, _) | Expr::Unary(_, owner) => pending.push(owner),
                    Expr::Call(owner, _, args) => {
                        pending.push(owner);
                        pending.extend(args);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn inertia(
    e: &mut Extractor<'_, '_>,
    flow: &mut Flow<'_, '_>,
    body: &Instance,
    existing: &HashSet<String>,
) -> RuleResult {
    let this = Value::this(e.name(body.name)?);
    let fields = e.fields(body)?;
    let methods = e.methods(body)?;
    if e.unique("body_inverse_inertia").is_none() {
        let angular = e.unique("body_angular_velocity");
        let x = e.unique("pos_x");
        let y = e.unique("pos_y");
        let apply = e.unique("body_apply_impulse");
        if let (Some(angular), Some(x), Some(y)) = (angular, x, y) {
            for (mid, name, _) in &methods {
                if Some(name) != apply.as_ref() || !e.index.bodies.contains_key(mid) {
                    continue;
                }
                let report = flow.analyze(e, body, *mid);
                if !report.complete {
                    continue;
                }
                let before = Value::read(this.clone(), angular.clone());
                for write in &report.writes {
                    if write.receiver != this || write.member.as_ref() != Some(&angular) {
                        continue;
                    }
                    let Expr::Binary("add", left, right) = write.value.expr() else {
                        continue;
                    };
                    let delta = if left == &before {
                        right
                    } else if right == &before {
                        left
                    } else {
                        continue;
                    };
                    let Expr::Binary("multiply", first, second) = delta.expr() else {
                        continue;
                    };
                    for (scale, cross) in [(first, second), (second, first)] {
                        let (Expr::Read(receiver, field), Expr::Binary("subtract", first, second)) =
                            (scale.expr(), cross.expr())
                        else {
                            continue;
                        };
                        if receiver != &this || field_at(&fields, Some(field)) != Some("Number") {
                            continue;
                        }
                        if cross_product(first, second, &x, &y)
                            && !existing.contains("body_inverse_inertia")
                        {
                            e.emit("body_inverse_inertia", field.clone(), body, *mid, "dataflow: angular velocity += inverse inertia * cross(point-center, impulse); equivalent negation/addition normalized", &[write.offset])?;
                        }
                    }
                }
            }
        }
    }
    if let Some(inverse) = e.unique("body_inverse_inertia")
        && e.unique("body_inertia").is_none()
    {
        for (mid, _, _) in &methods {
            if !e.index.bodies.contains_key(mid)
                || !has_member(
                    e,
                    &e.code(*mid)?,
                    &["setproperty", "initproperty"],
                    &inverse,
                )?
            {
                continue;
            }
            let report = flow.analyze(e, body, *mid);
            if !report.complete {
                continue;
            }
            for write in &report.writes {
                if write.receiver != this || write.member.as_ref() != Some(&inverse) {
                    continue;
                }
                let Expr::Binary("divide", numerator, denominator) = write.value.expr() else {
                    continue;
                };
                if !flow.constant(e, numerator)?.equals_i64(1) {
                    continue;
                }
                if let Expr::Read(owner, field) = denominator.expr()
                    && owner == &this
                    && field != &inverse
                    && field_at(&fields, Some(field)) == Some("Number")
                    && !existing.contains("body_inertia")
                {
                    e.emit("body_inertia", field.clone(), body, *mid, "dataflow: inverse inertia is one divided by the same-body Number field, through locals and numeric wrappers", &[write.offset])?;
                }
            }
        }
    }
    if let Some(inertia) = e.unique("body_inertia")
        && e.unique("body_get_inertia").is_none()
    {
        let expected = Value::read(this, inertia);
        for (mid, name, method) in methods {
            if !method.params.is_empty()
                || e.name(method.returns)? != "Number"
                || !e.index.bodies.contains_key(&mid)
            {
                continue;
            }
            let report = flow.analyze(e, body, mid);
            if report.complete
                && !report.returns.is_empty()
                && report.returns.iter().all(|node| node == &expected)
                && !existing.contains("body_get_inertia")
            {
                e.emit(
                    "body_get_inertia",
                    name,
                    body,
                    mid,
                    "dataflow: every reachable return yields the identified inertia field",
                    &[0],
                )?;
            }
        }
    }
    Ok(())
}

fn cross_product(first: &Value, second: &Value, x: &str, y: &str) -> bool {
    let (Expr::Binary("multiply", f0, f1), Expr::Binary("multiply", s0, s1)) =
        (first.expr(), second.expr())
    else {
        return false;
    };
    let impulse = Value::argument(1);
    let point = Value::argument(2);
    let impulse_y = Value::read(impulse.clone(), y.to_owned());
    let impulse_x = Value::read(impulse, x.to_owned());
    let point_x = Value::read(point.clone(), x.to_owned());
    for (arm, calculated_y) in [(f0, f1), (f1, f0)] {
        let Expr::Binary("subtract", actual_x, center_x) = arm.expr() else {
            continue;
        };
        if calculated_y != &impulse_y || actual_x != &point_x {
            continue;
        }
        let Expr::Read(center, key) = center_x.expr() else {
            continue;
        };
        if key != x {
            continue;
        }
        let arm_y = Value::new(Expr::Binary(
            "subtract",
            Value::read(point.clone(), y.to_owned()),
            Value::read(center.clone(), y.to_owned()),
        ));
        if (s0 == &arm_y && s1 == &impulse_x) || (s1 == &arm_y && s0 == &impulse_x) {
            return true;
        }
    }
    false
}

fn casting_duration(
    e: &mut Extractor<'_, '_>,
    flow: &mut Flow<'_, '_>,
    casting: &Instance,
    existing: &HashSet<String>,
) -> RuleResult {
    let info = e.unique("mouse_info_class_name");
    for (mid, _, method) in all_methods(e, casting)? {
        if !e.index.bodies.contains_key(&mid) || e.params(method)? != ["flash.events::Event"] {
            continue;
        }
        if let Some(info) = &info
            && !has_member(e, &e.code(mid)?, &["getlex"], info)?
        {
            continue;
        }
        let report = flow.analyze(e, casting, mid);
        if !report.complete {
            continue;
        }
        let mut grouped = IndexMap::<_, Vec<_>>::new();
        for write in &report.writes {
            let Expr::Read(receiver, singleton) = write.receiver.expr() else {
                continue;
            };
            let Expr::Class(Some(owner_name)) = receiver.expr() else {
                continue;
            };
            let Some(owner) = unique_class(e, owner_name.as_str()) else {
                continue;
            };
            if info.as_ref().is_some_and(|info| info != owner_name) {
                continue;
            }
            let Some(field) = write.member.as_ref() else {
                continue;
            };
            if field_at(&e.fields(owner)?, Some(field)) != Some("int")
                || !slot_names(e, owner, owner.name)?.contains(singleton)
            {
                continue;
            }
            grouped.entry((&write.receiver, field)).or_default().push((
                &write.value,
                write.offset,
                owner,
            ));
        }
        for ((receiver, field), writes) in grouped {
            if !writes
                .iter()
                .any(|(node, _, _)| !node.is_unknown() && !matches!(node.expr(), Expr::Read(_, _)))
            {
                continue;
            }
            let mut default = None;
            for (node, offset, owner) in writes {
                if let Expr::Read(parent, name) = node.expr()
                    && parent == receiver
                    && name != field
                    && field_at(&e.fields(owner)?, Some(name)) == Some("int")
                {
                    default = Some((offset, owner));
                    break;
                }
            }
            let Some((offset, owner)) = default else {
                continue;
            };
            let Expr::Read(_, singleton) = receiver.expr() else {
                continue;
            };
            for (key, value) in [
                ("casting_duration_class_name", e.name(owner.name)?),
                ("casting_duration_instance", singleton.clone()),
                ("casting_duration", field.clone()),
            ] {
                if !existing.contains(key) {
                    e.emit(key, value, casting, mid, "dataflow: casting Event writes computed duration and restores a different int default on the same verified singleton; identity wrappers and local spills are resolved", &[offset])?;
                }
            }
        }
    }
    Ok(())
}
