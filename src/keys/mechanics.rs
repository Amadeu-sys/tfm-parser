//! Identifies physical scalar declarations through verified arithmetic patterns.

use std::collections::HashSet;

use crate::abc::Instance;

use super::components::unique_class;
use super::constants::Constants;
use super::families::member;
use super::{Extractor, RuleResult};

fn reciprocal_fields(
    e: &mut Extractor<'_, '_>,
    class: &Instance,
    target: &str,
    constants: &mut Constants<'_, '_>,
) -> RuleResult<Vec<(String, usize, usize)>> {
    let numeric: HashSet<_> = e
        .fields(class)?
        .into_iter()
        .filter(|(_, (_, name))| name == "Number")
        .map(|(key, _)| key)
        .collect();
    let mut found = Vec::new();
    for (id, _, _) in e.methods(class)? {
        if !e.index.bodies.contains_key(&id) {
            continue;
        }
        let code = e.code(id)?;
        for (start, tail) in code.windows(4).enumerate() {
            if !tail[..3]
                .iter()
                .map(|op| op.name)
                .eq(["getlocal_0", "getproperty", "divide"])
                || !matches!(tail[3].name, "initproperty" | "setproperty")
                || member(e, &tail[3])? != target
            {
                continue;
            }
            let denominator = member(e, &tail[1])?;
            if denominator == target || !numeric.contains(&denominator) {
                continue;
            }
            let end = start + 3;
            for before in (end.saturating_sub(24)..start).rev() {
                if code[before].name != "getlocal_0" {
                    continue;
                }
                if constants
                    .expression(class, &code[before + 1..start])
                    .equals_i64(1)
                {
                    found.push((denominator, id, tail[3].offset));
                }
                break;
            }
        }
    }
    Ok(found)
}

pub(super) fn physical_scalars(e: &mut Extractor<'_, '_>) -> RuleResult {
    let Some(body) = unique_class(e, e.unique("physics_body_class_name").as_deref()) else {
        return Ok(());
    };
    let index = e.index;
    let numeric: HashSet<_> = e
        .fields(body)?
        .into_iter()
        .filter(|(_, (_, name))| name == "Number")
        .map(|(key, _)| key)
        .collect();
    let angular = e.unique("body_angular_velocity");
    let torque = e.unique("body_torque");
    let impulse = e.unique("body_apply_impulse");
    let components = [e.unique("pos_x"), e.unique("pos_y")];
    let mut constants = Constants::new(index);
    for (id, name, _) in e.methods(body)? {
        if impulse.as_deref() != Some(&name) || !index.bodies.contains_key(&id) {
            continue;
        }
        let code = e.code(id)?;
        let mut vector_writes = Vec::new();
        for (offset, op) in code.iter().enumerate() {
            if matches!(op.name, "setproperty" | "initproperty")
                && components.contains(&e.member(op)?)
            {
                vector_writes.push(offset);
            }
        }
        let [_, end] = vector_writes.as_slice() else {
            continue;
        };
        let tail = &code[end + 1..];
        let mut writes = Vec::new();
        let mut scales = HashSet::new();
        for op in tail {
            if matches!(op.name, "setproperty" | "initproperty") {
                writes.push(e.member(op)?);
            }
            if op.name == "getproperty" {
                let field = member(e, op)?;
                if numeric.contains(&field) && angular.as_deref() != Some(&field) {
                    scales.insert(field);
                }
            }
        }
        if writes.as_slice() == [angular.clone()]
            && scales.len() == 1
            && tail.iter().filter(|op| op.name == "subtract").count() >= 2
            && tail.iter().filter(|op| op.name == "multiply").count() >= 3
            && let Some(scale) = scales.into_iter().next()
        {
            e.emit(
                "body_inverse_inertia",
                scale,
                body,
                id,
                "unique angular impulse scale multiplying the contact lever-arm cross product",
                &[],
            )?;
        }
    }
    for (inverse, ordinary) in [
        ("body_inverse_mass", "body_mass"),
        ("body_inverse_inertia", "body_inertia"),
    ] {
        if let Some(target) = e.unique(inverse) {
            for (denominator, id, offset) in reciprocal_fields(e, body, &target, &mut constants)? {
                e.emit(
                    ordinary,
                    denominator,
                    body,
                    id,
                    &format!("verified reciprocal equation for {inverse}"),
                    &[offset],
                )?;
            }
        }
    }
    for (id, name, method) in e.methods(body)? {
        if !index.bodies.contains_key(&id) {
            continue;
        }
        let code = e.code(id)?;
        let params = e.params(method)?;
        let returns = e.name(method.returns)?;
        if params.is_empty()
            && returns == "Number"
            && code.iter().map(|op| op.name).eq([
                "getlocal_0",
                "pushscope",
                "getlocal_0",
                "getproperty",
                "returnvalue",
            ])
        {
            let field = e.member(&code[3])?;
            for (source, key) in [
                ("body_mass", "body_get_mass"),
                ("body_inertia", "body_get_inertia"),
            ] {
                if field == e.unique(source) {
                    e.emit(
                        key,
                        name.clone(),
                        body,
                        id,
                        &format!("direct Number getter for {source}"),
                        &[code[3].offset],
                    )?;
                }
            }
        }
        if params != ["Number"] || returns != "void" {
            continue;
        }
        if code.len() == 6
            && code.iter().map(|op| op.name).eq([
                "getlocal_0",
                "pushscope",
                "getlocal_0",
                "getlocal_1",
                code[4].name,
                "returnvoid",
            ])
            && matches!(code[4].name, "initproperty" | "setproperty")
            && e.member(&code[4])? == angular
        {
            e.emit(
                "body_set_angular_velocity",
                name.clone(),
                body,
                id,
                "Number argument assigned directly to angular velocity",
                &[code[4].offset],
            )?;
        }
        for seq in code.windows(6) {
            if seq[..5].iter().map(|op| op.name).eq([
                "getlocal_0",
                "getlocal_0",
                "getproperty",
                "getlocal_1",
                "add",
            ]) && matches!(seq[5].name, "initproperty" | "setproperty")
                && e.member(&seq[2])? == torque
                && e.member(&seq[5])? == torque
            {
                e.emit(
                    "body_apply_torque",
                    name.clone(),
                    body,
                    id,
                    "Number argument added to the force-derived torque accumulator",
                    &[seq[5].offset],
                )?;
            }
        }
    }
    Ok(())
}
