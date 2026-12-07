//! Structural evidence for the object-creation controller and its preview.

use indexmap::IndexMap;
use std::collections::BTreeSet;

use super::components::unique_class;
use super::constants::Constants;
use super::families::{DefaultValue, defaults, local_register, method_names, windows};
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg, slot_type};
use crate::abc::{Instance, Trait, TraitData};
use crate::instructions::Instruction;

pub(super) type Fields<'a> = IndexMap<String, (&'a Trait, String)>;

pub(super) fn controller_fields<'a>(
    e: &Extractor<'_, '_>,
    cls: &'a Instance,
) -> RuleResult<Fields<'a>> {
    let mut fields = e.fields(cls)?;
    for item in cls
        .static_traits
        .iter()
        .filter(|item| matches!(item.kind, 0 | 6))
    {
        fields.insert(e.name(item.name)?, (item, e.name(slot_type(item)?)?));
    }
    Ok(fields)
}

pub(super) fn field_at<'a>(fields: &'a Fields<'_>, name: Option<&str>) -> Option<&'a str> {
    name.and_then(|name| fields.get(name).map(|(_, kind)| kind.as_str()))
}

pub(super) fn slot_names(
    e: &Extractor<'_, '_>,
    cls: &Instance,
    type_id: usize,
) -> RuleResult<BTreeSet<String>> {
    cls.static_traits
        .iter()
        .filter_map(|item| match item.data {
            TraitData::Slot { type_name, .. } if type_name == type_id => Some(e.name(item.name)),
            _ => None,
        })
        .collect()
}

pub(super) fn has_member(
    e: &Extractor<'_, '_>,
    code: &[Instruction],
    opcodes: &[&str],
    name: &str,
) -> RuleResult<bool> {
    for op in code.iter().filter(|op| opcodes.contains(&op.name)) {
        if e.member(op)?.as_deref() == Some(name) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn boolean_assignments(
    e: &Extractor<'_, '_>,
    cls: &Instance,
    code: &[Instruction],
    constants: &mut Constants<'_, '_>,
    desired: bool,
) -> RuleResult<BTreeSet<String>> {
    let fields = controller_fields(e, cls)?;
    let owner = e.name(cls.name)?;
    let mut values = BTreeSet::new();
    for (i, op) in code.iter().enumerate() {
        if !matches!(op.name, "setproperty" | "initproperty") {
            continue;
        }
        let Some(field) = e.member(op)? else { continue };
        if field_at(&fields, Some(&field)) != Some("Boolean") {
            continue;
        }
        for start in (i.saturating_sub(11)..i).rev() {
            let before = &code[start];
            if before.name != "getlocal_0"
                && !(before.name == "getlex" && e.member(before)?.as_deref() == Some(&owner))
            {
                continue;
            }
            let value = constants.expression(cls, &code[start + 1..i]);
            if value.equals_i64(i64::from(desired)) {
                values.insert(field.clone());
            }
            break;
        }
    }
    Ok(values)
}

fn numeric(kind: &str) -> bool {
    matches!(kind, "int" | "uint" | "Number")
}

fn duration_bindings(
    e: &mut Extractor<'_, '_>,
    cls: &Instance,
    mid: usize,
    code: &[Instruction],
) -> RuleResult {
    for (i, op) in code
        .iter()
        .enumerate()
        .filter(|(_, op)| op.name == "setproperty")
    {
        let (start, wrapped) = if i >= 3 && code[i - 1].name.starts_with("getlocal") {
            (i - 3, false)
        } else if i >= 5
            && code[i - 1].name == "callproperty"
            && arg(&code[i - 1], code[i - 1].operands.len() - 1)? == 1
        {
            if code[i - 3].name != "getlex" || !code[i - 2].name.starts_with("getlocal") {
                continue;
            }
            let helper_name = e.member(&code[i - 3])?;
            let Some(helper) = unique_class(e, helper_name.as_deref()) else {
                continue;
            };
            let Some(called) = e.member(&code[i - 1])? else {
                continue;
            };
            let mut wrappers = 0;
            for (helper_mid, name, method) in all_methods(e, helper)? {
                if name != called
                    || !e.index.bodies.contains_key(&helper_mid)
                    || method.params.len() != 1
                    || !numeric(&e.name(method.params[0])?)
                    || !numeric(&e.name(method.returns)?)
                {
                    continue;
                }
                if e.code(helper_mid)?.iter().map(|op| op.name).eq([
                    "getlocal_0",
                    "pushscope",
                    "getlocal_1",
                    "returnvalue",
                ]) {
                    wrappers += 1;
                }
            }
            if wrappers != 1 {
                continue;
            }
            (i - 5, true)
        } else {
            continue;
        };
        if code[start].name != "getlex" || code[start + 1].name != "getproperty" {
            continue;
        }
        let Some(owner_name) = e.member(&code[start])? else {
            continue;
        };
        let Some(owner) = unique_class(e, owner_name.as_str()) else {
            continue;
        };
        let Some(singleton) = e.member(&code[start + 1])? else {
            continue;
        };
        let Some(field) = e.member(op)? else { continue };
        let fields = e.fields(owner)?;
        if field_at(&fields, Some(&field)) != Some("int")
            || !slot_names(e, owner, owner.name)?.contains(&singleton)
        {
            continue;
        }
        if wrapped {
            let mut restored = false;
            for seq in windows(
                code,
                &[
                    "getlex",
                    "getproperty",
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "setproperty",
                ],
            ) {
                if e.member(&seq[0])?.as_deref() == Some(&owner_name)
                    && e.member(&seq[2])?.as_deref() == Some(&owner_name)
                    && e.member(&seq[1])?.as_deref() == Some(&singleton)
                    && e.member(&seq[3])?.as_deref() == Some(&singleton)
                    && e.member(&seq[5])?.as_deref() == Some(&field)
                    && field_at(&fields, e.member(&seq[4])?.as_deref()) == Some("int")
                {
                    restored = true;
                    break;
                }
            }
            if !restored {
                continue;
            }
        }
        for (key, value) in [
            ("casting_duration_class_name", owner_name),
            ("casting_duration_instance", singleton),
            ("casting_duration", field),
        ] {
            e.emit(key, value, cls, mid, "creation Event stores duration on typed singleton; transparent numeric wrappers are verified from their body", &[op.offset])?;
        }
    }
    Ok(())
}

pub fn casting(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let mut factories = Vec::new();
    let expected_defaults = [
        DefaultValue::from(0_i32),
        DefaultValue::from(0_i32),
        DefaultValue::from(0_i32),
        DefaultValue::from(true),
    ];
    for cls in &index.classes {
        for (mid, name, method) in all_methods(e, cls)? {
            if e.params(method)? != ["int", "int", "int", "int", "Number", "Number", "Boolean"]
                || defaults(index, method)? != expected_defaults
                || !index.bodies.contains_key(&mid)
            {
                continue;
            }
            let code = e.code(mid)?;
            if let Some(op) = code.get(2) {
                let owner = e.name(cls.name)?;
                if op.name == "getlex" && e.member(op)?.as_deref() == Some(&owner) {
                    factories.push((cls, mid, name));
                    e.emit("create_class_name", owner, cls, mid, "creation controller owns seven-parameter int/Number/Boolean synchronization method", &[])?;
                }
            }
        }
    }
    let [(cls, create_mid, create_name)] = factories.as_slice() else {
        return Ok(());
    };
    let cls = *cls;
    let create_mid = *create_mid;
    let owner_name = e.name(cls.name)?;
    for key in ["create_function", "casting_sync_create"] {
        e.emit(
            key,
            create_name.clone(),
            cls,
            create_mid,
            "typed creation synchronization entry point with native defaults",
            &[],
        )?;
    }
    e.emit(
        "casting_class_name",
        owner_name.clone(),
        cls,
        create_mid,
        "verified native creation controller",
        &[],
    )?;
    let methods = all_methods(e, cls)?;
    let mut selections = Vec::new();
    let packet = e.unique("casting_packet_class_name");
    for (mid, name, method) in &methods {
        let mid = *mid;
        if e.params(method)? == ["int", "Boolean", "int", "Boolean"] {
            selections.push(mid);
            e.emit(
                "casting_select",
                name.clone(),
                cls,
                mid,
                "native int/Boolean/int/Boolean preview selection signature",
                &[],
            )?;
        }
        if let Some(packet) = packet.as_deref()
            && method.params.is_empty()
            && e.name(method.returns)? == "void"
            && index.bodies.contains_key(&mid)
            && has_member(e, &e.code(mid)?, &["constructprop"], packet)?
        {
            e.emit(
                "casting_submit",
                name.clone(),
                cls,
                mid,
                "submission constructs the protocol-identified casting packet",
                &[],
            )?;
        }
    }
    let fields = controller_fields(e, cls)?;
    let mut previews = Vec::new();
    for (field, (_, kind)) in &fields {
        let Some(preview) = unique_class(e, kind.as_str()) else {
            continue;
        };
        let (mut getters, mut setters) = (Vec::new(), Vec::new());
        for (mid, name, method) in method_names(e, preview, false)? {
            if !index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            if method.params.is_empty()
                && matches!(e.name(method.returns)?.as_str(), "Number" | "int")
                && has_member(e, &code, &["getproperty"], "rotation")?
            {
                getters.push((mid, name.clone()));
            }
            if let Some(&p) = method.params.first()
                && matches!(e.name(p)?.as_str(), "Number" | "int")
                && has_member(e, &code, &["setproperty"], "rotation")?
            {
                setters.push((mid, name));
            }
        }
        if !getters.is_empty() && !setters.is_empty() {
            previews.push((field, preview, getters, setters));
            e.emit(
                "casting_selected",
                field.clone(),
                cls,
                create_mid,
                "selected preview type exposes native rotation getter and setter",
                &[],
            )?;
        }
    }
    let [(selected, preview, getters, setters)] = previews.as_slice() else {
        return Ok(());
    };
    let selected = selected.as_str();
    let preview = *preview;
    for (key, candidates, reason) in [
        (
            "casting_rotation_get",
            getters,
            "numeric getter reads native display rotation",
        ),
        (
            "casting_rotation_set",
            setters,
            "numeric preview setter writes native display rotation",
        ),
    ] {
        for (mid, name) in candidates {
            e.emit(key, name.clone(), preview, *mid, reason, &[])?;
        }
    }
    let preview_fields = e.fields(preview)?;
    for &mid in &selections {
        if !index.bodies.contains_key(&mid) {
            continue;
        }
        let code = e.code(mid)?;
        for seq in windows(
            &code,
            &["getlex", "getproperty", "getlocal_1", "setproperty"],
        ) {
            let Some(field) = e.member(&seq[3])? else {
                continue;
            };
            if e.member(&seq[0])?.as_deref() == Some(&owner_name)
                && e.member(&seq[1])?.as_deref() == Some(selected)
                && field_at(&preview_fields, Some(&field)) == Some("int")
            {
                e.emit(
                    "casting_type",
                    field,
                    cls,
                    mid,
                    "selection assigns object type argument to typed preview int",
                    &[seq[3].offset],
                )?;
            }
        }
    }
    for (mid, _, method) in &methods {
        let mid = *mid;
        if !index.bodies.contains_key(&mid)
            || !method.params.is_empty()
            || e.name(method.returns)? != "void"
        {
            continue;
        }
        let code = e.code(mid)?;
        for (i, op) in code.iter().enumerate().skip(1) {
            if op.name != "setproperty" || code[i - 1].name != "not" {
                continue;
            }
            let Some(field) = e.member(op)? else { continue };
            if field_at(&preview_fields, Some(&field)) != Some("Boolean") {
                continue;
            }
            let before = &code[i.saturating_sub(12)..i];
            if !has_member(e, before, &["getproperty"], &field)? {
                continue;
            }
            for seq in windows(before, &["getlex", "getproperty"]) {
                if e.member(&seq[0])?.as_deref() == Some(&owner_name)
                    && e.member(&seq[1])?.as_deref() == Some(selected)
                {
                    e.emit(
                        "casting_variant",
                        field.clone(),
                        cls,
                        mid,
                        "zero-argument controller command inverts selected preview Boolean",
                        &[op.offset],
                    )?;
                    break;
                }
            }
        }
    }
    if index.bodies.contains_key(&preview.constructor) {
        let code = e.code(preview.constructor)?;
        let params = e.params(&index.methods[preview.constructor])?;
        for (kind, key) in [("int", "casting_type"), ("Boolean", "casting_variant")] {
            let Some(local) = params.iter().position(|p| p == kind).map(|i| i + 1) else {
                continue;
            };
            for seq in code.windows(2) {
                if !seq[0].name.starts_with("getlocal")
                    || local_register(&seq[0]) != Some(local)
                    || !matches!(seq[1].name, "setproperty" | "initproperty")
                {
                    continue;
                }
                let Some(field) = e.member(&seq[1])? else {
                    continue;
                };
                if field_at(&preview_fields, Some(&field)) == Some(kind) {
                    e.emit(
                        key,
                        field,
                        preview,
                        preview.constructor,
                        &format!("preview constructor assigns first {kind} argument"),
                        &[seq[1].offset],
                    )?;
                }
            }
        }
    }
    let mut clears = Vec::new();
    for (mid, name, method) in &methods {
        let mid = *mid;
        if !index.bodies.contains_key(&mid)
            || !method.params.is_empty()
            || e.name(method.returns)? != "void"
        {
            continue;
        }
        let code = e.code(mid)?;
        if has_member(e, &code, &["callpropvoid"], "removeChild")?
            && has_member(e, &code, &["setproperty", "initproperty"], selected)?
        {
            clears.push(mid);
            e.emit(
                "casting_clear",
                name.clone(),
                cls,
                mid,
                "clear operation detaches preview display and resets selected field",
                &[],
            )?;
        }
    }
    let mut constants = Constants::new(index);
    let (mut enabled, mut disabled) = (BTreeSet::new(), BTreeSet::new());
    for &mid in &selections {
        if index.bodies.contains_key(&mid) {
            enabled.extend(boolean_assignments(
                e,
                cls,
                &e.code(mid)?,
                &mut constants,
                true,
            )?);
        }
    }
    for mid in clears {
        disabled.extend(boolean_assignments(
            e,
            cls,
            &e.code(mid)?,
            &mut constants,
            false,
        )?);
    }
    if let Some(&selection) = selections.first() {
        for field in enabled.intersection(&disabled) {
            e.emit(
                "casting_active",
                field.clone(),
                cls,
                selection,
                "same Boolean enabled by selection and disabled by clear",
                &[],
            )?;
        }
        if e.unique("casting_active").is_none() {
            let shared: Vec<_> = fields
                .iter()
                .filter(|(field, (_, kind))| {
                    *kind == "Boolean" && field_at(&preview_fields, Some(field)) == Some("Boolean")
                })
                .collect();
            if let [(field, _)] = shared.as_slice() {
                for (mid, _, _) in &methods {
                    if index.bodies.contains_key(mid)
                        && has_member(
                            e,
                            &e.code(*mid)?,
                            &["getproperty", "setproperty", "initproperty"],
                            field,
                        )?
                    {
                        e.emit("casting_active", (*field).clone(), cls, selection, "unique live Boolean shared by verified creation controller and its selected preview", &[])?;
                        break;
                    }
                }
            }
        }
    }
    let player_name = e.unique("player_class_name");
    let player = unique_class(e, player_name.as_deref());
    let player_singletons = player
        .map(|cls| slot_names(e, cls, cls.name))
        .transpose()?
        .unwrap_or_default();
    let root_name = e.unique("game_root_class_name");
    let root_fields = unique_class(e, root_name.as_deref())
        .map(|cls| e.fields(cls))
        .transpose()?
        .unwrap_or_default();
    let chat = e.unique("chat_instance");
    for (mid, _, method) in methods {
        if !index.bodies.contains_key(&mid) {
            continue;
        }
        let code = e.code(mid)?;
        if let Some(player_name) = player_name.as_deref().filter(|_| player.is_some()) {
            for seq in windows(&code, &["getlex", "getproperty"]) {
                let Some(member) = e.member(&seq[1])? else {
                    continue;
                };
                if e.member(&seq[0])?.as_deref() == Some(player_name)
                    && player_singletons.contains(&member)
                {
                    e.emit(
                        "casting_actor_instance",
                        member,
                        cls,
                        mid,
                        "creation controller reads a self-typed static Player actor",
                        &[seq[1].offset],
                    )?;
                }
            }
        }
        if let Some(root_name) = root_name.as_deref() {
            for (i, op) in code.iter().enumerate() {
                if op.name != "callpropvoid" || e.member(op)?.as_deref() != Some("addEventListener")
                {
                    continue;
                }
                let before = &code[i.saturating_sub(12)..i];
                if !has_member(e, before, &["getproperty"], "MOUSE_DOWN")? {
                    continue;
                }
                for seq in windows(before, &["getlex", "getproperty", "getproperty"]) {
                    let Some(field) = e.member(&seq[2])? else {
                        continue;
                    };
                    if e.member(&seq[0])?.as_deref() == Some(root_name)
                        && e.member(&seq[1])? == chat
                        && field_at(&root_fields, Some(&field)) == Some("flash.display::MovieClip")
                    {
                        e.emit(
                            "casting_surface",
                            field,
                            cls,
                            mid,
                            "root MovieClip is target of native casting MOUSE_DOWN listener",
                            &[op.offset],
                        )?;
                    }
                }
            }
        }
        if e.params(method)? == ["flash.events::Event"] {
            duration_bindings(e, cls, mid, &code)?;
        }
    }
    Ok(())
}
