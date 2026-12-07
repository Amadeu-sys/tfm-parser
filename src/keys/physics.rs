use std::collections::{HashMap, HashSet};

use crate::abc::{Instance, Trait};
use crate::instructions::Instruction;

use super::{Extractor, RuleResult, integer, method_id, slot_type};

fn names(code: &[Instruction], expected: &[&str]) -> bool {
    code.iter().map(|op| op.name).eq(expected.iter().copied())
}

fn writes(op: &Instruction) -> bool {
    matches!(op.name, "setproperty" | "initproperty")
}

fn property(e: &Extractor<'_, '_>, op: &Instruction, name: &str) -> RuleResult<bool> {
    Ok(e.member(op)?.as_deref() == Some(name))
}

fn members(e: &Extractor<'_, '_>, code: &[Instruction], filter: impl Fn(&Instruction) -> bool) -> RuleResult<Vec<(String, usize)>> {
    let mut found = Vec::new();
    for op in code.iter().filter(|op| filter(op)) {
        if let Some(name) = e.member(op)? {
            found.push((name, op.offset));
        }
    }
    Ok(found)
}

type Components = HashSet<String>;
type Assignment = (String, usize);

fn vectors<'a>(e: &mut Extractor<'a, '_>) -> RuleResult<Option<(&'a Instance, Components)>> {
    let mut found = Vec::new();
    for class in &e.index.classes {
        if e.params(&e.index.methods[class.constructor])? != ["Number", "Number"] { continue; }
        let numeric: HashSet<_> = e.fields(class)?.into_iter().filter_map(|(name, (_, kind))| (kind == "Number").then_some(name)).collect();
        if numeric.len() != 2 { continue; }
        let code = e.code(class.constructor)?;
        let mut assigned: [Option<Assignment>; 2] = [None, None];
        for pair in code.windows(3) {
            if pair[0].name != "getlocal_0" || !writes(&pair[2]) { continue; }
            let local = match pair[1].name { "getlocal_1" => 0, "getlocal_2" => 1, _ => continue };
            if let Some(field) = e.member(&pair[2])? && numeric.contains(&field) {
                assigned[local] = Some((field, pair[2].offset));
            }
        }
        let [Some(x), Some(y)] = assigned else { continue };
        if x.0 == y.0 { continue; }
        let mut magnitude = false;
        for (id, _, method) in e.methods(class)? {
            if !method.params.is_empty() || e.name(method.returns)? != "Number" || !e.index.bodies.contains_key(&id) { continue; }
            let code = e.code(id)?;
            let reads: HashSet<_> = members(e, &code, |op| op.name == "getproperty")?.into_iter().map(|(name, _)| name).collect();
            if numeric.is_subset(&reads) && code.iter().filter(|op| op.name == "multiply").count() >= 2
                && members(e, &code, |op| matches!(op.name, "callproperty" | "callpropvoid"))?.iter().any(|(name, _)| name == "sqrt")
            { magnitude = true; }
        }
        if magnitude { found.push((class, x, y)); }
    }
    if found.len() != 1 {
        for (class, _, _) in found {
            e.emit("b2vec2", e.name(class.name)?, class, class.constructor, "two Number components with vector magnitude method", &[])?;
        }
        return Ok(None);
    }
    let Some((class, x, y)) = found.pop() else { return Ok(None); };
    for key in ["b2vec2", "player_pos_class_name"] {
        e.emit(key, e.name(class.name)?, class, class.constructor, "two Number components and sqrt(x*x+y*y) magnitude", &[])?;
    }
    for ((field, offset), local, keys) in [(x.clone(), "getlocal_1", ["pos_x", "physics_state_vx"]), (y.clone(), "getlocal_2", ["pos_y", "physics_state_vy"])] {
        for key in keys {
            e.emit(key, field.clone(), class, class.constructor, &format!("component assigned from constructor {local}"), &[offset])?;
        }
    }
    Ok(Some((class, HashSet::from([x.0, y.0]))))
}

struct Update {
    method: usize,
    name: String,
    field: String,
    code: super::Code,
    first_write: usize,
}

fn bodies<'a>(e: &mut Extractor<'a, '_>, vector: &Instance, components: &Components) -> RuleResult<Option<&'a Instance>> {
    let vector_name = e.name(vector.name)?;
    let mut candidates = Vec::new();
    for class in &e.index.classes {
        let vector_fields: HashSet<_> = e.fields(class)?.into_iter().filter_map(|(name, (_, kind))| (kind == vector_name).then_some(name)).collect();
        if vector_fields.len() < 2 { continue; }
        let (mut forces, mut impulses) = (Vec::new(), Vec::new());
        for (id, name, method) in e.methods(class)? {
            if e.params(method)? != [vector_name.as_str(), vector_name.as_str()] || e.name(method.returns)? != "void" { continue; }
            let code = e.code(id)?;
            let mut first_write = None;
            for (i, op) in code.iter().enumerate().filter(|(_, op)| writes(op)) {
                if e.member(op)?.is_some_and(|name| components.contains(&name)) {
                    first_write = Some(i);
                    break;
                }
            }
            let Some(first_write) = first_write else { continue; };
            let prefix = &code[..first_write];
            let used: HashSet<_> = members(e, prefix, |op| op.name == "getproperty")?.into_iter()
                .filter_map(|(name, _)| vector_fields.contains(&name).then_some(name)).collect();
            if used.len() != 1 { continue; }
            let Some(field) = used.into_iter().next() else { continue; };
            let dest = if prefix.iter().any(|op| op.name == "multiply") { &mut impulses } else { &mut forces };
            dest.push(Update { method: id, name, field, code, first_write });
        }
        if forces.len() == 1 && impulses.len() == 1
            && let (Some(force), Some(impulse)) = (forces.pop(), impulses.pop())
        {
            candidates.push((class, force, impulse));
        }
    }
    for (class, _, _) in &candidates {
        e.emit("physics_body_class_name", e.name(class.name)?, class, class.constructor, "paired force/impulse methods taking two vectors", &[])?;
    }
    if candidates.len() != 1 { return Ok(None); }
    let Some((class, force, impulse)) = candidates.pop() else { return Ok(None); };
    let mut getters = HashMap::<String, Vec<(usize, String)>>::new();
    for (mid, name, _) in e.methods(class)? {
        if !e.index.bodies.contains_key(&mid) { continue; }
        let code = e.code(mid)?;
        if names(&code, &["getlocal_0", "pushscope", "getlocal_0", "getproperty", "returnvalue"])
            && let Some(field) = e.member(&code[3])?
        { getters.entry(field).or_default().push((mid, name)); }
    }
    for (key, group, value, reason) in [
        ("body_apply_force", &force, &force.name, "unscaled accumulation into force vector"),
        ("body_force", &force, &force.field, "vector updated by unscaled force accumulation"),
        ("body_apply_impulse", &impulse, &impulse.name, "vector impulse scaled before component update"),
        ("get_linear_velocity", &impulse, &impulse.field, "linear velocity field updated by impulse"),
    ] {
        e.emit(key, value.clone(), class, group.method, reason, &[])?;
    }
    if let Some(getters) = getters.get(&impulse.field) {
        for (mid, name) in getters {
            e.emit("body_get_velocity", name.clone(), class, *mid, "getter returning impulse-updated velocity field", &[])?;
        }
    }
    let body_fields = e.fields(class)?;
    let numeric: HashSet<_> = body_fields.iter().filter_map(|(name, (_, kind))| (kind == "Number").then_some(name.clone())).collect();
    let scales: HashSet<_> = members(e, &impulse.code[..impulse.first_write], |op| op.name == "getproperty")?.into_iter()
        .filter_map(|(name, _)| numeric.contains(&name).then_some(name)).collect();
    if scales.len() == 1 && let Some(inverse_mass) = scales.into_iter().next() {
        e.emit("body_inverse_mass", inverse_mass.clone(), class, impulse.method, "unique scalar used before first linear impulse component write", &[])?;
        for (mid, name, method) in e.methods(class)? {
            if !method.params.is_empty() || e.name(method.returns)? != "Number" || !e.index.bodies.contains_key(&mid) { continue; }
            let code = e.code(mid)?;
            if names(&code, &["getlocal_0", "pushscope", "pushbyte", "getlocal_0", "getproperty", "divide", "returnvalue"])
                && integer(&code[2], 0)? == 1 && property(e, &code[4], &inverse_mass)?
            { e.emit("body_get_mass", name, class, mid, "getter returning reciprocal of inverse mass", &[])?; }
        }
    }
    for (group, key) in [(&force, "body_torque"), (&impulse, "body_angular_velocity")] {
        let assigned: Vec<_> = members(e, &group.code, writes)?.into_iter().filter(|(name, _)| numeric.contains(name)).collect();
        if assigned.iter().map(|(name, _)| name).collect::<HashSet<_>>().len() == 1 && let Some((field, offset)) = assigned.last() {
            e.emit(key, field.clone(), class, group.method, &format!("scalar accumulation accompanying vector {key}"), &[*offset])?;
            if key == "body_angular_velocity" && let Some(getters) = getters.get(field) {
                for (mid, name) in getters {
                    e.emit("body_get_angular_velocity", name.clone(), class, *mid, "getter of scalar angular impulse update", &[])?;
                }
            }
        }
    }
    for (field, (_, kind)) in body_fields {
        let Some([owner]) = e.index.class_names.get(kind.as_bytes()).map(Vec::as_slice) else { continue; };
        let declared = e.fields(&e.index.classes[*owner])?;
        if !declared.get("position").is_some_and(|(_, kind)| kind == &vector_name) { continue; }
        e.emit("get_x_form", field.clone(), class, class.constructor, "typed transform containing position:Vec2", &[])?;
        e.emit("physics_transform_class_name", kind, class, class.constructor, "declared type of transform field", &[])?;
        if let Some(getters) = getters.get(&field) {
            for (mid, name) in getters {
                e.emit("body_get_transform", name.clone(), class, *mid, "getter returning typed transform field", &[])?;
            }
        }
        for (mid, name, method) in e.methods(class)? {
            if !e.index.bodies.contains_key(&mid) { continue; }
            let code = e.code(mid)?;
            if names(&code, &["getlocal_0", "pushscope", "getlocal_0", "getproperty", "getproperty", "returnvalue"])
                && property(e, &code[3], &field)? && property(e, &code[4], "position")? && e.name(method.returns)? == vector_name
            { e.emit("body_get_position", name.clone(), class, mid, "getter returning transform.position as Vec2", &[])?; }
            if e.params(method)? == [vector_name.as_str(), "Number"] {
                e.emit("change_player_pos", name, class, mid, "body transform setter with vector position and numeric angle", &[])?;
            }
        }
    }
    Ok(Some(class))
}

fn players(e: &mut Extractor<'_, '_>, body: &Instance) -> RuleResult {
    let body_name = e.name(body.name)?;
    let mut found = Vec::new();
    for class in &e.index.classes {
        let fields: Vec<_> = e.fields(class)?.into_iter().filter_map(|(name, (_, kind))| (kind == body_name).then_some(name)).collect();
        let [field] = fields.as_slice() else { continue; };
        let mut methods = Vec::new();
        for (mid, name, method) in e.methods(class)? {
            if e.params(method)? == ["Boolean", "int"] && method.optional.len() == 1 && e.name(method.returns)? == "void" && e.index.bodies.contains_key(&mid) {
                methods.push((mid, name));
            }
        }
        if methods.len() == 1 && let Some(jump) = methods.pop() { found.push((class, field.clone(), jump)); }
    }
    for (class, _, (mid, _)) in &found {
        e.emit("player_class_name", e.name(class.name)?, class, *mid, "typed physics body and jump(Boolean,int) method", &[])?;
    }
    if let [(class, field, (mid, jump))] = found.as_slice() {
        e.emit("player_physics", field.clone(), class, *mid, "unique physics-body-typed player field", &[])?;
        e.emit("jump", jump.clone(), class, *mid, "player method with Boolean,int and one optional argument", &[])?;
    }
    Ok(())
}

pub(super) fn physics(e: &mut Extractor<'_, '_>) -> RuleResult {
    if let Some((vector, components)) = vectors(e)? && let Some(body) = bodies(e, vector, &components)? { players(e, body)?; }
    Ok(())
}

pub(super) fn interface_methods(e: &mut Extractor<'_, '_>) -> RuleResult {
    for class in &e.index.classes {
        for (mid, name, method) in e.methods(class)? {
            let signature = e.params(method)?;
            if signature == ["String", "Function", "int"] && method.optional.len() == 2 {
                e.emit("set_box", name.clone(), class, mid, "text control signature with callback and numeric parameter", &[])?;
            }
            if signature == ["Boolean"] && method.optional.len() == 1 && e.index.bodies.contains_key(&mid) {
                let code = e.code(mid)?;
                if members(e, &code[..code.len().min(12)], |op| op.name == "coerce")?.iter().any(|(name, _)| name == "flash.display::DisplayObject") {
                    e.emit("set_draggable", name, class, mid, "Boolean optional parameter and DisplayObject drag setup", &[])?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn log_windows(e: &mut Extractor<'_, '_>) -> RuleResult {
    for class in &e.index.classes {
        if e.params(&e.index.methods[class.constructor])? != ["int", "String"] { continue; }
        let mut dictionaries = Vec::new();
        for entry in class.static_traits.iter().filter(|entry| matches!(entry.kind, 0 | 6)) {
            if e.name(slot_type(entry)?)? == "flash.utils::Dictionary" { dictionaries.push(e.name(entry.name)?); }
        }
        let [dictionary] = dictionaries.as_slice() else { continue; };
        let class_name = e.name(class.name)?;
        for entry in class.static_traits.iter().filter(|entry: &&Trait| entry.kind == 1) {
            let mid = method_id(entry)?;
            let method = &e.index.methods[mid];
            if e.params(method)? != ["int", "String", "String"] || e.name(method.returns)? != "void" { continue; }
            let code = e.code(mid)?;
            let mut construct = false;
            for op in code.iter().filter(|op| op.name == "construct") {
                if integer(op, 0)? == 2 { construct = true; break; }
            }
            if !construct || !members(e, &code, |op| op.name == "getlex")?.iter().any(|(name, _)| name == &class_name)
                || !members(e, &code, |op| op.name == "getproperty")?.iter().any(|(name, _)| name == dictionary) { continue; }
            let calls: Vec<_> = code.iter().filter(|op| op.name == "callpropvoid").collect();
            let [call] = calls.as_slice() else { continue; };
            if integer(call, call.operands.len() - 1)? != 1 { continue; }
            for (key, value) in [("log_window_class_name", class_name.clone()), ("log_window_append", e.name(entry.name)?), ("log_window_registry", dictionary.clone())] {
                e.emit(key, value, class, mid, "native text-log window registry/factory and append", &[call.offset])?;
            }
        }
    }
    Ok(())
}
