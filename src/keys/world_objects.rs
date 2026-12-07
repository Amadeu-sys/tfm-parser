use std::collections::HashSet;

use indexmap::IndexMap;

use crate::abc::MultinameArgs;
use crate::instructions::Instruction;

use super::components::{inherits, unique_class};
use super::families::{generic_base, has_member, last_arg, local_register, member, method_names};
use super::widgets::{all_methods, field_type};
use super::{Extractor, RuleResult, slot_type};

pub(super) fn local_windows<'a, 'b>(code: &'a [Instruction], names: &'b [&'b str]) -> impl Iterator<Item = &'a [Instruction]> + use<'a, 'b> {
    code.windows(names.len().max(1)).filter(move |seq| seq.iter().zip(names.iter().copied()).all(|(op, name)| {
        op.name == name || (name == "getlocal" && op.name.starts_with("getlocal_"))
    }))
}

pub(super) fn coerced_locals(e: &Extractor<'_, '_>, code: &[Instruction], kind: &str) -> RuleResult<HashSet<usize>> {
    let mut registers = HashSet::new();
    for seq in code.windows(2) {
        if seq[0].name == "coerce" && seq[1].name.starts_with("setlocal") && member(e, &seq[0])? == kind
            && let Some(register) = local_register(&seq[1])
        { registers.insert(register); }
    }
    Ok(registers)
}

pub(super) fn world_objects(e: &mut Extractor<'_, '_>) -> RuleResult {
    let (Some(world), Some(body)) = (unique_class(e, e.unique("physics_world_class_name").as_deref()), e.unique("physics_body_class_name")) else { return Ok(()); };
    let mut destroyers = Vec::new();
    for (id, name, method) in method_names(e, world, false)? {
        if e.params(method)? == [body.as_str()] && e.name(method.returns)? == "void" && e.index.bodies.contains_key(&id) {
            destroyers.push((id, name));
        }
    }
    let [(id, destroy)] = destroyers.as_slice() else { return Ok(()); };
    e.emit("world_destroy_body", destroy.clone(), world, *id, "unique native World method accepting one Body and returning void", &[])?;
    let mut owned: IndexMap<String, HashSet<String>> = IndexMap::new();
    let mut disposed: IndexMap<String, HashSet<String>> = IndexMap::new();
    for class in &e.index.classes {
        let fields: HashSet<_> = e.fields(class)?.into_iter().filter_map(|(field, (_, kind))| (kind == body).then_some(field)).collect();
        if fields.is_empty() { continue; }
        let class_name = e.name(class.name)?;
        for (id, name, method) in method_names(e, class, false)? {
            if method.params.len() != method.optional.len() || !e.index.bodies.contains_key(&id) { continue; }
            let code = e.code(id)?;
            let mut uses_body = false;
            for op in code.iter().filter(|op| op.name == "getproperty") {
                if fields.contains(&member(e, op)?) { uses_body = true; break; }
            }
            if !uses_body { continue; }
            for op in code.iter().filter(|op| op.name == "callpropvoid") {
                if member(e, op)? == *destroy && last_arg(op)? == 1 {
                    disposed.entry(class_name.clone()).or_default().insert(name);
                    break;
                }
            }
        }
        owned.insert(class_name, fields);
    }
    let mut body_elements = HashSet::new();
    for class in &e.index.classes {
        let name = e.name(class.name)?;
        for roles in [&mut owned, &mut disposed] {
            let mut inherited = HashSet::new();
            for (base, names) in roles.iter() {
                if inherits(e, Some(&name), base)? { inherited.extend(names.iter().cloned()); }
            }
            if !inherited.is_empty() { roles.entry(name.clone()).or_default().extend(inherited); }
        }
        if inherits(e, Some(&name), &body)? { body_elements.insert(name); }
    }
    for scene in &e.index.classes {
        let mut lists = IndexMap::new();
        for (field, (entry, _)) in e.fields(scene)? {
            let id = slot_type(entry)?;
            if let Some(Some(multi)) = e.index.multinames.get(id)
                && let MultinameArgs::Generic(_, args) = &multi.args && let [arg] = args.as_slice()
                && generic_base(e, id)? == "__AS3__.vec::Vector"
            {
                let element = e.name(*arg)?;
                if owned.contains_key(&element) || body_elements.contains(&element) { lists.insert(field, element); }
            }
        }
        if lists.is_empty() { continue; }
        for (id, name, method) in all_methods(e, scene)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            let Some(first) = method.params.first() else { continue; };
            if e.name(*first)? != "int" || method.params.len().checked_sub(method.optional.len()) != Some(1) || e.name(method.returns)? != "void" { continue; }
            let code = e.code(id)?;
            let mut kinds = HashSet::new();
            for op in code.iter().filter(|op| op.name == "coerce") {
                let name = member(e, op)?;
                if owned.contains_key(&name) || body_elements.contains(&name) { kinds.insert(name); }
            }
            let mut matching = Vec::new();
            for kind in kinds {
                if disposes(e, &code, &kind, destroy, owned.get(&kind), disposed.get(&kind), body_elements.contains(&kind))? {
                    matching.push(kind);
                }
            }
            let [element_name] = matching.as_slice() else { continue; };
            let Some(element) = unique_class(e, element_name.as_str()) else { continue; };
            for (caller, _, _) in all_methods(e, scene)? {
                if !e.index.bodies.contains_key(&caller) { continue; }
                let flow = e.code(caller)?;
                let registers = coerced_locals(e, &flow, element_name)?;
                for seq in local_windows(&flow, &["greaterthan", "iffalse", "getlocal_0", "getlocal", "getproperty", "callpropvoid"]) {
                    let field = member(e, &seq[4])?;
                    if !local_register(&seq[3]).is_some_and(|local| registers.contains(&local)) || member(e, &seq[5])? != name
                        || last_arg(&seq[5])? != 1 || !matches!(field_type(e, element, &field)?.as_deref(), Some("int" | "uint")) { continue; }
                    e.emit("remove_shaman_obj", name.clone(), scene, id, "int scene removal disposes a typed body-owning element and is called by age/threshold cleanup", &[])?;
                    e.emit("shaman_obj_var", field, scene, caller, "threshold cleanup passes the element integer identifier to verified scene removal", &[seq[4].offset])?;
                    let mut related = Vec::new();
                    for (field, kind) in &lists {
                        if kind == element_name && has_member(e, &flow, &["getproperty"], field)? { related.push(field); }
                    }
                    if let [related] = related.as_slice() {
                        e.emit("shaman_obj_list", (*related).clone(), scene, caller, "threshold cleanup reads the unique Vector of verified body-owning scene elements", &[])?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn disposes(e: &Extractor<'_, '_>, code: &[Instruction], kind: &str, destroy: &str, owned: Option<&HashSet<String>>, disposed: Option<&HashSet<String>>, is_body: bool) -> RuleResult<bool> {
    for op in code.iter().filter(|op| op.name == "callpropvoid") {
        if let Some(disposed) = disposed && disposed.contains(&member(e, op)?) { return Ok(true); }
    }
    let registers = coerced_locals(e, code, kind)?;
    let uses_register = |op: &Instruction| local_register(op).is_some_and(|local| registers.contains(&local));
    if is_body {
        for seq in local_windows(code, &["getlocal", "callpropvoid"]) {
            if uses_register(&seq[0]) && member(e, &seq[1])? == destroy && last_arg(&seq[1])? == 1 { return Ok(true); }
        }
    }
    if let Some(owned) = owned {
        for seq in local_windows(code, &["getlocal", "getproperty", "callpropvoid"]) {
            if uses_register(&seq[0]) && owned.contains(&member(e, &seq[1])?) && member(e, &seq[2])? == destroy && last_arg(&seq[2])? == 1 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
