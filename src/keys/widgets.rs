//! Typed native widget factories and callbacks.

use std::collections::HashSet;

use crate::abc::Instance;

use super::components::{inherits, unique_class};
use super::families::{
    DeclaredMethod, declared_methods, has_member, last_arg, member, method_names, windows,
};
use super::{Extractor, RuleResult, slot_type};

pub(super) fn all_methods<'a>(
    e: &Extractor<'a, '_>,
    class: &Instance,
) -> RuleResult<Vec<DeclaredMethod<'a>>> {
    let mut methods = declared_methods(e, class)?;
    let mut seen = HashSet::new();
    for (id, name) in [
        (class.constructor, "<constructor>"),
        (class.initializer, "<initializer>"),
    ] {
        let method = e
            .index
            .methods
            .get(id)
            .ok_or_else(|| format!("Invalid method index: {id}"))?;
        methods.push((id, name.to_owned(), method));
    }
    methods.retain(|(id, _, _)| seen.insert(*id));
    Ok(methods)
}

pub(super) fn field_type(
    e: &Extractor<'_, '_>,
    class: &Instance,
    field: &str,
) -> RuleResult<Option<String>> {
    let mut current = Some(class);
    let mut seen = HashSet::new();
    while let Some(class) = current {
        if !seen.insert(class.name) {
            break;
        }
        if let Some((_, kind)) = e.fields(class)?.shift_remove(field) {
            return Ok(Some(kind));
        }
        current = unique_class(e, e.name(class.parent)?.as_str());
    }
    Ok(None)
}

struct Deferred<'a> {
    owner_key: &'static str,
    owner: String,
    key: &'static str,
    value: String,
    class: &'a Instance,
    method: usize,
    reason: &'static str,
    offset: Option<usize>,
}

pub(super) fn widget_factories(e: &mut Extractor<'_, '_>) -> RuleResult {
    let Some(element) = e.unique("ui_element_class_name") else {
        return Ok(());
    };
    let index = e.index;
    let mut pending = Vec::new();
    for class in &index.classes {
        for (id, _, method) in declared_methods(e, class)? {
            if !index.bodies.contains_key(&id) || !method.optional.is_empty() {
                continue;
            }
            let params = e.params(method)?;
            if params != ["String", &element] && params != ["String", &element, "Function"] {
                continue;
            }
            let owner = e.name(method.returns)?;
            let Some(target) = unique_class(e, owner.as_str()) else {
                continue;
            };
            let code = e.code(id)?;
            if !has_member(e, &code, &["constructprop"], &owner)? {
                continue;
            }
            if params.len() == 2 {
                let mut selections = Vec::new();
                for (method_id, name, method) in method_names(e, target, false)? {
                    if e.params(method)? == ["int"]
                        && method.optional.is_empty()
                        && method.returns == target.name
                    {
                        selections.push((method_id, name));
                    }
                }
                let [(method_id, name)] = selections.as_slice() else {
                    continue;
                };
                e.emit(
                    "ui_items_list_class_name",
                    owner.clone(),
                    class,
                    id,
                    "String/component factory constructs typed list with fluent int selection",
                    &[],
                )?;
                pending.push(Deferred {
                    owner_key: "ui_items_list_class_name",
                    owner,
                    key: "select_item",
                    value: name.clone(),
                    class: target,
                    method: *method_id,
                    reason: "unique int -> list fluent selection method",
                    offset: None,
                });
            } else {
                let mut toggles = Vec::new();
                for (method_id, name, signature) in method_names(e, target, false)? {
                    if e.params(signature)? != ["flash.events::Event"]
                        || !index.bodies.contains_key(&method_id)
                    {
                        continue;
                    }
                    for seq in windows(
                        &e.code(method_id)?,
                        &[
                            "getlocal_0",
                            "getlocal_0",
                            "getproperty",
                            "not",
                            "callpropvoid",
                        ],
                    ) {
                        let field = member(e, &seq[2])?;
                        let setter = member(e, &seq[4])?;
                        if field_type(e, target, &field)?.as_deref() != Some("Boolean")
                            || last_arg(&seq[4])? != 1
                        {
                            continue;
                        }
                        for (other, other_name, signature) in method_names(e, target, false)? {
                            if other_name != setter
                                || e.params(signature)? != ["Boolean"]
                                || !index.bodies.contains_key(&other)
                            {
                                continue;
                            }
                            for assignment in windows(
                                &e.code(other)?,
                                &["getlocal_0", "getlocal_1", "initproperty"],
                            ) {
                                if member(e, &assignment[2])? == field {
                                    toggles.push((
                                        method_id,
                                        name.clone(),
                                        field.clone(),
                                        seq[4].offset,
                                    ));
                                    break;
                                }
                            }
                        }
                    }
                }
                let [(method_id, name, field, offset)] = toggles.as_slice() else {
                    continue;
                };
                e.emit(
                    "ui_check_button_class_name",
                    owner.clone(),
                    class,
                    id,
                    "String/component/callback factory constructs verified Boolean toggle widget",
                    &[],
                )?;
                for (key, value, reason) in [
                    (
                        "check_button_exec",
                        name.clone(),
                        "Event handler negates selection and calls its verified Boolean setter",
                    ),
                    (
                        "is_selected",
                        field.clone(),
                        "Boolean selection read and inverted by checkbox Event handler",
                    ),
                ] {
                    pending.push(Deferred {
                        owner_key: "ui_check_button_class_name",
                        owner: owner.clone(),
                        key,
                        value,
                        class: target,
                        method: *method_id,
                        reason,
                        offset: Some(*offset),
                    });
                }
                for seq in windows(&code, &["getproperty", "getlocal_1", "setproperty"]) {
                    let text = member(e, &seq[0])?;
                    if member(e, &seq[2])? == "text"
                        && inherits(
                            e,
                            field_type(e, target, &text)?.as_deref(),
                            "flash.text::TextField",
                        )?
                    {
                        pending.push(Deferred { owner_key: "ui_check_button_class_name", owner: owner.clone(), key: "text_field2", value: text,
                            class, method: id, reason: "checkbox factory assigns label argument to its typed TextField", offset: Some(seq[2].offset) });
                    }
                }
            }
        }
    }
    for candidate in pending {
        if e.unique(candidate.owner_key).as_deref() == Some(&candidate.owner) {
            e.emit(
                candidate.key,
                candidate.value,
                candidate.class,
                candidate.method,
                candidate.reason,
                candidate.offset.as_slice(),
            )?;
        }
    }
    Ok(())
}

pub(super) fn widget_text(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    for class in &index.classes {
        for (id, _, _) in all_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            for seq in windows(
                &e.code(id)?,
                &[
                    "add",
                    "coerce_s",
                    "setlocal_1",
                    "getlocal_0",
                    "getproperty",
                    "getproperty",
                    "getlocal_1",
                    "setproperty",
                    "getlocal_1",
                    "getproperty",
                ],
            ) {
                if member(e, &seq[7])? != "text" || member(e, &seq[9])? != "length" {
                    continue;
                }
                let owner = field_type(e, class, &member(e, &seq[4])?)?;
                let Some(owner) = unique_class(e, owner.as_deref()) else {
                    continue;
                };
                let text = member(e, &seq[5])?;
                if inherits(
                    e,
                    field_type(e, owner, &text)?.as_deref(),
                    "flash.text::TextField",
                )? {
                    e.emit("text_field", text, class, id, "composed String assigned through typed nested TextField before measuring its length", &[seq[7].offset])?;
                }
            }
        }
    }
    let Some(input) = unique_class(e, e.unique("ui_input_class_name").as_deref()) else {
        return Ok(());
    };
    let input_name = e.name(input.name)?;
    for class in &index.classes {
        for (id, _, _) in all_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            let code = e.code(id)?;
            for seq in windows(
                &code,
                &["getlocal_2", "getproperty", "getproperty", "convert_i"],
            ) {
                let field = member(e, &seq[1])?;
                if member(e, &seq[2])? == "caretIndex"
                    && e.unique("ui_input_text_field").as_deref() == Some(&field)
                    && inherits(
                        e,
                        field_type(e, input, &field)?.as_deref(),
                        "flash.text::TextField",
                    )?
                    && has_member(e, &code, &["coerce", "getlex"], &input_name)?
                {
                    e.emit("chat_text_field", field, class, id, "identified native input field supplies integer caret index in typed input handler", &[seq[2].offset])?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn preparation_layers(e: &mut Extractor<'_, '_>) -> RuleResult {
    let Some(manager) = unique_class(e, e.unique("prep_ui_class_name").as_deref()) else {
        return Ok(());
    };
    let index = e.index;
    let manager_name = e.name(manager.name)?;
    let mut slots = HashSet::new();
    for slot in &manager.static_traits {
        if matches!(slot.kind, 0 | 6) && slot_type(slot)? == manager.name {
            slots.insert(e.name(slot.name)?);
        }
    }
    let mut shapes = Vec::new();
    for class in &index.classes {
        for (id, _, _) in all_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            let code = e.code(id)?;
            for (i, pair) in code.windows(2).enumerate() {
                if pair[0].name != "getlex"
                    || member(e, &pair[0])? != manager_name
                    || pair[1].name != "getproperty"
                {
                    continue;
                }
                let field = member(e, &pair[1])?;
                if !slots.contains(&field) {
                    continue;
                }
                if has_member(e, &code[i.saturating_sub(9)..i], &["getproperty"], "TIMER")? {
                    e.emit(
                        "prep_ui4_instance",
                        field.clone(),
                        class,
                        id,
                        "self-typed preparation layer used by native TIMER listener",
                        &[pair[1].offset],
                    )?;
                }
                for j in i + 2..(i + 12).min(code.len() - 1) {
                    if code[j].name == "callpropvoid"
                        && code[j + 1].name == "findpropstrict"
                        && member(e, &code[j + 1])? == "flash.display::Shape"
                    {
                        shapes.push((field.clone(), class, id, pair[1].offset));
                    }
                }
            }
        }
    }
    if let Some(timer) = e.unique("prep_ui4_instance") {
        for (field, class, id, offset) in shapes {
            if field != timer {
                e.emit(
                    "prep_ui1_instance",
                    field,
                    class,
                    id,
                    "different self-typed preparation layer immediately before Shape construction",
                    &[offset],
                )?;
            }
        }
    }
    Ok(())
}
