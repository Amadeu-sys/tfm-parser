//! Structural rules for native interfaces, scenes and related declarations.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::abc::{AbcIndex, Instance, Method, MultinameArgs, Trait};
use crate::instructions::Instruction;

use super::components::unique_class;
use super::constants::Constants;
use super::{Extractor, RuleResult, arg, method_id, slot_type};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum DefaultValue {
    Number(f64),
    Text(Vec<u8>),
    Null,
    Unresolved(u8, usize),
}

impl From<bool> for DefaultValue {
    fn from(value: bool) -> Self {
        Self::Number(f64::from(u8::from(value)))
    }
}

impl From<i32> for DefaultValue {
    fn from(value: i32) -> Self {
        Self::Number(f64::from(value))
    }
}

impl From<f64> for DefaultValue {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<&str> for DefaultValue {
    fn from(value: &str) -> Self {
        Self::Text(value.as_bytes().to_vec())
    }
}

pub(super) fn defaults(index: &AbcIndex<'_>, method: &Method) -> RuleResult<Vec<DefaultValue>> {
    method
        .optional
        .iter()
        .map(|&(value, kind)| {
            let missing = || format!("Invalid optional constant index: {value}");
            Ok(match kind {
                1 => DefaultValue::Text(index.strings.get(value).ok_or_else(missing)?.to_vec()),
                3 => DefaultValue::Number(f64::from(*index.ints.get(value).ok_or_else(missing)?)),
                4 => DefaultValue::Number(f64::from(*index.uints.get(value).ok_or_else(missing)?)),
                6 => DefaultValue::Number(*index.doubles.get(value).ok_or_else(missing)?),
                0x0a => false.into(),
                0x0b => true.into(),
                0x0c => DefaultValue::Null,
                _ => DefaultValue::Unresolved(kind, value),
            })
        })
        .collect()
}

pub(super) fn generic_base(e: &Extractor<'_, '_>, type_id: usize) -> RuleResult<String> {
    let name = if let Some(Some(name)) = e.index.multinames.get(type_id)
        && let MultinameArgs::Generic(base, _) = name.args
    {
        base
    } else {
        type_id
    };
    e.name(name)
}

pub(super) fn windows<'code, 'names>(
    code: &'code [Instruction],
    names: &'names [&'names str],
) -> impl Iterator<Item = &'code [Instruction]> + use<'code, 'names> {
    code.windows(names.len().max(1))
        .filter(move |sequence| sequence.iter().map(|op| op.name).eq(names.iter().copied()))
}

pub(super) type DeclaredMethod<'a> = (usize, String, &'a Method);

pub(super) fn method_names<'a>(
    e: &Extractor<'a, '_>,
    class: &Instance,
    static_mode: bool,
) -> RuleResult<Vec<DeclaredMethod<'a>>> {
    let traits = if static_mode {
        &class.static_traits
    } else {
        &class.traits
    };
    traits
        .iter()
        .filter(|member| matches!(member.kind, 1..=3))
        .map(|member| {
            let id = method_id(member)?;
            let method = e
                .index
                .methods
                .get(id)
                .ok_or_else(|| format!("Invalid method index: {id}"))?;
            Ok((id, e.name(member.name)?, method))
        })
        .collect()
}

pub(super) fn declared_methods<'a>(
    e: &Extractor<'a, '_>,
    class: &Instance,
) -> RuleResult<Vec<DeclaredMethod<'a>>> {
    let mut methods = method_names(e, class, false)?;
    methods.extend(method_names(e, class, true)?);
    Ok(methods)
}

pub(super) fn local_register(op: &Instruction) -> Option<usize> {
    match op.name {
        "getlocal" | "setlocal" => arg(op, 0).ok(),
        "getlocal_0" | "setlocal_0" => Some(0),
        "getlocal_1" | "setlocal_1" => Some(1),
        "getlocal_2" | "setlocal_2" => Some(2),
        "getlocal_3" | "setlocal_3" => Some(3),
        _ => None,
    }
}

pub(super) fn field_kind<'a>(
    fields: &'a IndexMap<String, (&Trait, String)>,
    field: Option<&str>,
) -> Option<&'a str> {
    fields.get(field?).map(|(_, kind)| kind.as_str())
}

pub(super) fn has_member(
    e: &Extractor<'_, '_>,
    code: &[Instruction],
    ops: &[&str],
    name: &str,
) -> RuleResult<bool> {
    for op in code.iter().filter(|op| ops.contains(&op.name)) {
        if e.member(op)?.as_deref() == Some(name) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn member(e: &Extractor<'_, '_>, op: &Instruction) -> RuleResult<String> {
    e.member(op)?
        .ok_or_else(|| format!("Missing member operand at {}", op.offset))
}

pub(super) fn last_arg(op: &Instruction) -> RuleResult<usize> {
    let position = op
        .operands
        .len()
        .checked_sub(1)
        .ok_or_else(|| format!("Missing argument at {}", op.offset))?;
    arg(op, position)
}

fn prefix(code: &[Instruction], limit: usize) -> &[Instruction] {
    &code[..code.len().min(limit)]
}

fn classes_named<'a>(
    e: &Extractor<'a, '_>,
    name: &str,
) -> impl Iterator<Item = &'a Instance> + use<'a> {
    let index = e.index;
    index
        .class_names
        .get(name.as_bytes())
        .into_iter()
        .flatten()
        .map(|id| &index.classes[*id])
}

pub(super) fn interface(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let mut button_types = Vec::new();
    let signature_rules: [(&[&str], Vec<DefaultValue>, &str); 6] = [
        (
            &["Function", "Object", "Boolean"],
            vec![DefaultValue::Null, DefaultValue::Null, true.into()],
            "on_mouse_click",
        ),
        (
            &["Function", "Object", "Boolean"],
            vec![DefaultValue::Null, DefaultValue::Null, false.into()],
            "check_box_callback",
        ),
        (
            &["Boolean", "int", "Boolean"],
            vec![60.into(), false.into()],
            "set_scrollable",
        ),
        (
            &["String", "Boolean", "Boolean"],
            vec![true.into(), true.into()],
            "set_display_text",
        ),
        (
            &["String", "Function", "Object", "Boolean"],
            vec![DefaultValue::Null, false.into()],
            "add_to_list",
        ),
        (
            &["int", "int", "Boolean", "int", "int", "int"],
            vec![0.into(), 0.into()],
            "set_shape",
        ),
    ];
    for class in &index.classes {
        let constructor = &index.methods[class.constructor];
        if e.params(constructor)? == ["String", "int"]
            && defaults(index, constructor)? == ["".into(), 0.into()]
        {
            e.emit(
                "ui_check_box_class_name",
                e.name(class.name)?,
                class,
                class.constructor,
                "String,int constructor with empty-label and zero defaults",
                &[],
            )?;
            if index.bodies.contains_key(&class.constructor) {
                for op in e
                    .code(class.constructor)?
                    .iter()
                    .filter(|op| op.name == "constructprop")
                {
                    let name = member(e, op)?;
                    if let Some(target) = unique_class(e, name.as_str())
                        && e.name(target.parent)? == "flash.text::TextField"
                    {
                        e.emit(
                            "ui_text_field_class_name",
                            name,
                            class,
                            class.constructor,
                            "checkbox constructs a native TextField subclass",
                            &[op.offset],
                        )?;
                    }
                }
            }
        }
        let slots: Vec<_> = class
            .traits
            .iter()
            .filter(|member| matches!(member.kind, 0 | 6))
            .collect();
        for seq in slots.windows(3) {
            if generic_base(e, slot_type(seq[0])?)? == "__AS3__.vec::Vector"
                && e.name(slot_type(seq[2])?)? == "flash.utils::Timer"
            {
                let kind = e.name(slot_type(seq[1])?)?;
                if index.class_names.contains_key(kind.as_bytes()) {
                    e.emit(
                        "ui_element_class_name",
                        kind,
                        class,
                        class.constructor,
                        "component type declared between a Vector and Timer field",
                        &[],
                    )?;
                }
            }
        }
        for (id, name, method) in declared_methods(e, class)? {
            let signature = e.params(method)?;
            let optional = defaults(index, method)?;
            for (expected, values, key) in &signature_rules {
                if signature == *expected && optional == *values {
                    let reason = format!(
                        "native UI signature/defaults: ['{}']",
                        expected.join("', '")
                    );
                    e.emit(key, name.clone(), class, id, &reason, &[])?;
                }
            }
            let signature: Vec<_> = signature.iter().map(String::as_str).collect();
            if !index.bodies.contains_key(&id)
                || !matches!(
                    signature.as_slice(),
                    ["flash.events::FocusEvent"]
                        | ["String"]
                        | ["int", "int", "int"]
                        | ["int", "String"]
                        | ["flash.display::DisplayObject", "Boolean", "Boolean"]
                        | []
                )
            {
                continue;
            }
            let code = e.code(id)?;
            match signature.as_slice() {
                ["flash.events::FocusEvent"] => {
                    for seq in windows(prefix(&code, 12), &["pushnull", "coerce"]) {
                        if let Some(button) = unique_class(e, member(e, &seq[1])?.as_str()) {
                            button_types.push((button, class, id, seq[1].offset));
                        }
                    }
                }
                ["String"] => {
                    for seq in windows(
                        &code,
                        &[
                            "getlex",
                            "getlocal_0",
                            "getlocal_1",
                            "callpropvoid",
                            "returnvoid",
                        ],
                    ) {
                        if has_member(e, &code, &["setproperty", "initproperty"], "mouseEnabled")? {
                            e.emit(
                                "ui_manager_class_name",
                                member(e, &seq[0])?,
                                class,
                                id,
                                "mouse-enabled text control dispatches to UI manager",
                                &[seq[0].offset],
                            )?;
                            e.emit(
                                "on_mouse_box",
                                member(e, &seq[3])?,
                                class,
                                id,
                                "manager callback receiving text control and label",
                                &[seq[3].offset],
                            )?;
                        }
                    }
                }
                ["int", "int", "int"] if optional == [0.into()] => {
                    for seq in windows(
                        prefix(&code, 12),
                        &["getlex", "getlocal_0", "getlocal_3", "callpropvoid"],
                    ) {
                        e.emit(
                            "main_ui_class_name",
                            member(e, &seq[0])?,
                            class,
                            id,
                            "UI placement method delegates instance and layer to manager",
                            &[seq[0].offset],
                        )?;
                        e.emit(
                            "add_ui",
                            member(e, &seq[3])?,
                            class,
                            id,
                            "UI manager placement callback",
                            &[seq[3].offset],
                        )?;
                    }
                }
                ["int", "String"] if optional == [DefaultValue::Null] => {
                    let returns = e.name(method.returns)?;
                    if has_member(e, prefix(&code, 10), &["coerce"], "flash.utils::ByteArray")?
                        && index.class_names.contains_key(returns.as_bytes())
                    {
                        e.emit("ui_sprite2_class_name", returns, class, id, "return type of sprite resource factory with int,String and ByteArray local", &[])?;
                    }
                }
                ["flash.display::DisplayObject", "Boolean", "Boolean"]
                    if optional == [false.into(), false.into()] =>
                {
                    for op in prefix(&code, 20).iter().filter(|op| op.name == "coerce") {
                        let value = member(e, op)?;
                        if index.class_names.contains_key(value.as_bytes()) {
                            e.emit(
                                "ui_sprite_class_name",
                                value,
                                class,
                                id,
                                "DisplayObject wrapper factory casts its resulting sprite",
                                &[op.offset],
                            )?;
                            break;
                        }
                    }
                }
                [] if e.name(method.returns)? == e.name(class.name)? => {
                    for seq in windows(
                        &code,
                        &[
                            "getlocal_0",
                            "getproperty",
                            "callpropvoid",
                            "getlocal_0",
                            "returnvalue",
                        ],
                    ) {
                        let field = member(e, &seq[1])?;
                        if member(e, &seq[2])? == "clear"
                            && last_arg(&seq[2])? == 0
                            && field_kind(&e.fields(class)?, Some(&field))
                                == Some("flash.utils::ByteArray")
                        {
                            for (key, value) in [
                                ("packet_out_class_name", e.name(class.name)?),
                                ("reset_ui", name.clone()),
                                ("socket_data", field.clone()),
                                ("packet_out_bytes", field),
                            ] {
                                e.emit(
                                    key,
                                    value,
                                    class,
                                    id,
                                    "fluent packet reset clears its typed ByteArray field",
                                    &[seq[2].offset],
                                )?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for (button, owner, source, offset) in button_types {
        for (id, name, method) in method_names(e, button, false)? {
            if e.params(method)? != ["Boolean"]
                || !method.optional.is_empty()
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            let code = e.code(id)?;
            for seq in windows(
                prefix(&code, 12),
                &["getlocal_0", "getlocal_1", "initproperty", "getlocal_1"],
            ) {
                let field = member(e, &seq[2])?;
                if field_kind(&e.fields(button)?, Some(&field)) != Some("Boolean") {
                    continue;
                }
                e.emit(
                    "ui_button_class_name",
                    e.name(button.name)?,
                    owner,
                    source,
                    "FocusEvent casts to button with Boolean state setter",
                    &[offset],
                )?;
                e.emit(
                    "set_button_state",
                    name.clone(),
                    button,
                    id,
                    "setter assigns its Boolean argument then branches on it",
                    &[seq[2].offset],
                )?;
                e.emit(
                    "button_state",
                    field,
                    button,
                    id,
                    "Boolean button state field",
                    &[seq[2].offset],
                )?;
            }
        }
    }
    if let Some(element) = e.unique("ui_element_class_name") {
        for class in classes_named(e, &element) {
            for (id, _, method) in method_names(e, class, false)? {
                if e.params(method)? != ["int", "int"]
                    || e.name(method.returns)? != element
                    || !index.bodies.contains_key(&id)
                {
                    continue;
                }
                for seq in windows(
                    &e.code(id)?,
                    &[
                        "getlex",
                        "getproperty",
                        "callpropvoid",
                        "getlocal_0",
                        "getlocal_3",
                        "callpropvoid",
                        "getlocal_3",
                        "returnvalue",
                    ],
                ) {
                    e.emit(
                        "prep_ui_class_name",
                        member(e, &seq[0])?,
                        class,
                        id,
                        "two-int component constructor prepares and attaches new element",
                        &[seq[0].offset],
                    )?;
                    e.emit(
                        "set_prep_ui",
                        member(e, &seq[2])?,
                        class,
                        id,
                        "native prepare callback for newly constructed UI element",
                        &[seq[2].offset],
                    )?;
                    e.emit(
                        "add_ui_element",
                        member(e, &seq[5])?,
                        class,
                        id,
                        "instance attaches newly constructed UI element",
                        &[seq[5].offset],
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn scene(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    for class in &index.classes {
        let ctor = &index.methods[class.constructor];
        let signature = e.params(ctor)?;
        if signature.len() == 3
            && signature[1..] == ["int", "int"]
            && defaults(index, ctor)? == [0.into(), 0.into()]
            && index.class_names.contains_key(signature[0].as_bytes())
        {
            let name = e.name(class.name)?;
            e.emit(
                "CheeHoleC",
                name.clone(),
                class,
                class.constructor,
                "scene item constructor with typed owner and optional int,int coordinates",
                &[],
            )?;
            for slot in class
                .traits
                .iter()
                .chain(&class.static_traits)
                .filter(|slot| matches!(slot.kind, 0 | 6))
            {
                if e.name(slot_type(slot)?)? == name {
                    e.emit(
                        "CheeHole1",
                        e.name(slot.name)?,
                        class,
                        class.constructor,
                        "scene item self-typed registry slot",
                        &[],
                    )?;
                }
            }
        }
    }
    for class in &index.classes {
        for (id, _, _) in declared_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            let code = e.code(id)?;
            for seq in windows(
                &code,
                &[
                    "getlocal_2",
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "setproperty",
                    "getlocal_2",
                    "getproperty",
                ],
            ) {
                if member(e, &seq[5])? == "y" && member(e, &seq[6])? == "y" {
                    for (key, at) in [
                        ("map_class_name", 1),
                        ("map_instance", 2),
                        ("obj_container", 3),
                        ("player_clip", 8),
                    ] {
                        e.emit(
                            key,
                            member(e, &seq[at])?,
                            class,
                            id,
                            "scene display y copied to player display and its clip",
                            &[seq[6].offset],
                        )?;
                    }
                }
            }
            for seq in windows(&code, &["getproperty", "dup", "setlocal_1", "initproperty"]) {
                if member(e, &seq[0])? == "_I" {
                    e.emit(
                        "tfm_obj_container",
                        member(e, &seq[3])?,
                        class,
                        id,
                        "instance stores native object container _I",
                        &[seq[3].offset],
                    )?;
                }
            }
        }
    }
    let (Some(manager), Some(instance)) = (e.unique("map_class_name"), e.unique("map_instance"))
    else {
        return Ok(());
    };
    for class in &index.classes {
        for (id, _, _) in declared_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            for seq in windows(
                &e.code(id)?,
                &[
                    "setproperty",
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "findpropstrict",
                ],
            ) {
                if member(e, &seq[0])? == "x"
                    && member(e, &seq[1])? == manager
                    && member(e, &seq[2])? == instance
                    && member(e, &seq[4])? == "int"
                {
                    e.emit(
                        "clip_fromage",
                        member(e, &seq[3])?,
                        class,
                        id,
                        "scene cheese clip accessed after display x positioning",
                        &[seq[3].offset],
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn gates(e: &mut Extractor<'_, '_>) -> RuleResult {
    type GateRule<'a> = (&'a [&'a str], usize, &'a str, &'a str, &'a str, &'a str);
    let index = e.index;
    for class in &index.classes {
        for (id, _, _) in declared_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            let code = e.code(id)?;
            let cases: [GateRule<'_>; 2] = [
                (
                    &[
                        "dup",
                        "iftrue",
                        "pop",
                        "getlex",
                        "getproperty",
                        "convert_b",
                        "iffalse",
                        "returnvoid",
                    ],
                    3,
                    "timer_class_name",
                    "timer_prop",
                    "Boolean static spawn gate ending in early return",
                    "static Boolean used by spawn early-return gate",
                ),
                (
                    &[
                        "getlocal_3",
                        "getproperty",
                        "not",
                        "dup",
                        "iffalse",
                        "pop",
                        "getlex",
                        "getproperty",
                        "convert_b",
                        "iffalse",
                    ],
                    6,
                    "move_class_name",
                    "move_free",
                    "movement gate combines player state with static Boolean",
                    "static Boolean in movement gate",
                ),
            ];
            for (pattern, start, owner_key, field_key, owner_reason, field_reason) in cases {
                for seq in windows(&code, pattern) {
                    let owner = member(e, &seq[start])?;
                    let Some(target) = unique_class(e, owner.as_str()) else {
                        continue;
                    };
                    let field = member(e, &seq[start + 1])?;
                    for slot in target
                        .static_traits
                        .iter()
                        .filter(|slot| matches!(slot.kind, 0 | 6))
                    {
                        if e.name(slot.name)? == field && e.name(slot_type(slot)?)? == "Boolean" {
                            e.emit(
                                owner_key,
                                owner.clone(),
                                class,
                                id,
                                owner_reason,
                                &[seq[start + 1].offset],
                            )?;
                            e.emit(
                                field_key,
                                field.clone(),
                                class,
                                id,
                                field_reason,
                                &[seq[start + 1].offset],
                            )?;
                            break;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn local_player(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let (Some(player), Some(body), Some(physics)) = (
        e.unique("player_class_name"),
        e.unique("physics_body_class_name"),
        e.unique("player_physics"),
    ) else {
        return Ok(());
    };
    for class in &index.classes {
        if e.name(class.parent)? != "flash.display::MovieClip" {
            continue;
        }
        let class_name = e.name(class.name)?;
        let mut static_fields = IndexMap::new();
        for slot in class
            .static_traits
            .iter()
            .filter(|slot| matches!(slot.kind, 0 | 6))
        {
            static_fields.insert(e.name(slot.name)?, e.name(slot_type(slot)?)?);
        }
        let fields = e.fields(class)?;
        for (id, _, method) in method_names(e, class, true)? {
            if !method.params.is_empty()
                || e.name(method.returns)? != body
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            for seq in windows(
                &e.code(id)?,
                &[
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "returnvalue",
                ],
            ) {
                let singleton = member(e, &seq[1])?;
                let field = member(e, &seq[2])?;
                if member(e, &seq[0])? != class_name
                    || static_fields.get(&singleton) != Some(&class_name)
                    || field_kind(&fields, Some(&field)) != Some(&player)
                    || member(e, &seq[3])? != physics
                {
                    continue;
                }
                e.emit(
                    "player",
                    field,
                    class,
                    id,
                    "static accessor: typed game singleton -> Player -> body",
                    &[seq[2].offset],
                )?;
                e.emit(
                    "game_root_class_name",
                    class_name.clone(),
                    class,
                    id,
                    "native game MovieClip declaring typed singleton/body accessor",
                    &[],
                )?;
                e.emit(
                    "chat_instance",
                    singleton,
                    class,
                    id,
                    "self-typed static singleton used by local body accessor",
                    &[seq[1].offset],
                )?;
            }
        }
    }
    for class in &index.classes {
        let fields = e.fields(class)?;
        for (id, _, method) in method_names(e, class, false)? {
            let returns = e.name(method.returns)?;
            if !method.params.is_empty()
                || (returns != body && returns != "*")
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            for seq in windows(
                &e.code(id)?,
                &[
                    "getlocal_0",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "returnvalue",
                ],
            ) {
                if member(e, &seq[3])? != physics {
                    continue;
                }
                let root_field = member(e, &seq[1])?;
                let player_field = member(e, &seq[2])?;
                let Some(root) = unique_class(e, field_kind(&fields, Some(&root_field))) else {
                    continue;
                };
                if field_kind(&e.fields(root)?, Some(&player_field)) != Some(&player)
                    || e.name(root.parent)? != "flash.display::MovieClip"
                {
                    continue;
                }
                e.emit(
                    "player",
                    player_field,
                    class,
                    id,
                    "typed access chain component -> game MovieClip -> Player -> physics body",
                    &[seq[2].offset],
                )?;
                let ctor = &index.methods[class.constructor];
                if e.params(ctor)? == ["int", "int", "int"] && ctor.optional.is_empty() {
                    e.emit(
                        "chat_class_name",
                        e.name(class.name)?,
                        class,
                        id,
                        "three-int chat component exposes local physics through typed game root",
                        &[],
                    )?;
                    e.emit(
                        "chat_instance",
                        root_field,
                        class,
                        id,
                        "chat component field referencing native game MovieClip",
                        &[seq[1].offset],
                    )?;
                }
            }
        }
    }
    let (Some(chat_name), Some(root_field)) =
        (e.unique("game_root_class_name"), e.unique("chat_instance"))
    else {
        return Ok(());
    };
    for class in classes_named(e, &chat_name) {
        let mut fields = e.fields(class)?;
        for slot in class
            .static_traits
            .iter()
            .filter(|slot| matches!(slot.kind, 0 | 6))
        {
            fields.insert(e.name(slot.name)?, (slot, e.name(slot_type(slot)?)?));
        }
        let Some(root) = unique_class(e, field_kind(&fields, Some(&root_field))) else {
            continue;
        };
        let player_class = classes_named(e, &player)
            .next()
            .ok_or_else(|| format!("'{player}'"))?;
        let root_fields = e.fields(root)?;
        let player_fields = e.fields(player_class)?;
        for (id, _, _) in declared_methods(e, class)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            let code = e.code(id)?;
            let mut has_name_lookup = false;
            for seq in windows(&code, &["getproperty", "callproperty"]) {
                let field = member(e, &seq[0])?;
                if member(e, &seq[1])? == "toLowerCase"
                    && field_kind(&player_fields, Some(&field)) == Some("String")
                {
                    e.emit(
                        "player_name",
                        field,
                        class,
                        id,
                        "chat name lookup lowercases a declared Player String field",
                        &[seq[0].offset],
                    )?;
                    has_name_lookup = true;
                }
            }
            if has_name_lookup {
                for seq in windows(&code, &["getproperty", "getproperty"]) {
                    let field = member(e, &seq[1])?;
                    if member(e, &seq[0])? == root_field
                        && matches!(
                            field_kind(&root_fields, Some(&field)),
                            Some("flash.utils::Dictionary" | "Array")
                        )
                    {
                        e.emit(
                            "player_list",
                            field,
                            class,
                            id,
                            "chat name lookup reads player collection from typed game root",
                            &[seq[1].offset],
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn movement_packet(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let (Some(player_name), Some(packet_name), Some(body_name)) = (
        e.unique("player_class_name"),
        e.unique("packet_out_class_name"),
        e.unique("physics_body_class_name"),
    ) else {
        return Ok(());
    };
    let (Some(player), Some(packet), Some(body)) = (
        unique_class(e, player_name.as_str()),
        unique_class(e, packet_name.as_str()),
        unique_class(e, body_name.as_str()),
    ) else {
        return Ok(());
    };
    let player_fields = e.fields(player)?;
    let body_fields = e.fields(body)?;
    let mut writers = Vec::new();
    for (id, name, method) in method_names(e, packet, false)? {
        if e.params(method)? == ["Boolean"]
            && index.bodies.contains_key(&id)
            && has_member(e, &e.code(id)?, &["callpropvoid"], "writeBoolean")?
        {
            writers.push(name);
        }
    }
    let [writer] = writers.as_slice() else {
        return Ok(());
    };
    for class in &index.classes {
        for (id, name, method) in method_names(e, class, true)? {
            if e.params(method)? != [&player_name, "int"]
                || e.name(method.returns)? != packet_name
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            let code = e.code(id)?;
            let reads = code
                .iter()
                .filter(|op| op.name == "getproperty")
                .map(|op| e.member(op))
                .collect::<RuleResult<HashSet<_>>>()?;
            if ![
                e.unique("player_physics"),
                e.unique("pos_x"),
                e.unique("pos_y"),
            ]
            .iter()
            .all(|value| reads.contains(value))
            {
                continue;
            }
            let mut flags = Vec::new();
            let mut serialized = Vec::new();
            for seq in windows(&code, &["getlocal_1", "getproperty", "callpropvoid"]) {
                let field = member(e, &seq[1])?;
                let Some((_, kind)) = player_fields.get(&field) else {
                    continue;
                };
                if last_arg(&seq[2])? != 1 {
                    continue;
                }
                let write = member(e, &seq[2])?;
                if write == *writer && kind == "Boolean" {
                    flags.push((field.clone(), seq[1].offset));
                }
                serialized.push((field, seq[1].offset, write));
            }
            if flags.len() != 3 {
                continue;
            }
            for (key, (field, offset)) in
                ["player_moving_right", "player_moving_left", "is_jumping"]
                    .into_iter()
                    .zip(&flags)
            {
                e.emit(
                    key,
                    field.clone(),
                    class,
                    id,
                    "ordered native movement Boolean serialization: right,left,jump",
                    &[*offset],
                )?;
            }
            e.emit(
                "packets_class_name",
                e.name(class.name)?,
                class,
                id,
                "native movement factory owner, typed Player,int -> packet",
                &[],
            )?;
            e.emit(
                "move_player_packet",
                name,
                class,
                id,
                "factory serializes player directions, transform and velocity",
                &[],
            )?;
            for (field, offset, write) in serialized {
                if offset <= flags[2].1
                    || write == *writer
                    || !matches!(
                        field_kind(&player_fields, Some(&field)),
                        Some("int" | "uint")
                    )
                {
                    continue;
                }
                let jump = e.unique("jump");
                for (method_id, method_name, _) in method_names(e, player, false)? {
                    if jump.as_deref() == Some(&method_name)
                        && has_member(
                            e,
                            &e.code(method_id)?,
                            &["initproperty", "setproperty"],
                            &field,
                        )?
                    {
                        e.emit(
                            "current_frame",
                            field.clone(),
                            class,
                            id,
                            "integer serialized after jump and updated by native jump animation",
                            &[offset],
                        )?;
                        break;
                    }
                }
            }
            let mut numeric = Vec::new();
            for seq in windows(&code, &["getlocal", "getproperty"]) {
                let field = member(e, &seq[1])?;
                if field_kind(&body_fields, Some(&field)) == Some("Number") {
                    numeric.push((field, seq[1].offset));
                }
            }
            if numeric.len() == 2 {
                for (key, (field, offset)) in ["friction_charge", "friction_rate"]
                    .into_iter()
                    .zip(numeric)
                {
                    e.emit(
                        key,
                        field,
                        class,
                        id,
                        "ordered scalar body fields after movement velocity",
                        &[offset],
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn chat(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    for class in &index.classes {
        let constructor = &index.methods[class.constructor];
        if e.params(constructor)? != ["int", "int", "int"]
            || !constructor.optional.is_empty()
            || !index.bodies.contains_key(&class.constructor)
        {
            continue;
        }
        let code = e.code(class.constructor)?;
        if code.iter().any(|op| op.name == "applytype")
            && has_member(e, &code, &["initproperty"], "mouseEnabled")?
        {
            e.emit(
                "chat_class_name",
                e.name(class.name)?,
                class,
                class.constructor,
                "three-int chat constructor builds typed vector and initializes mouse interaction",
                &[],
            )?;
        }
    }
    for class in &index.classes {
        let constructor = &index.methods[class.constructor];
        if e.params(constructor)? == ["int", "String", "Function"]
            && defaults(index, constructor)? == [DefaultValue::Null]
        {
            e.emit(
                "chat_class_name2",
                e.name(class.name)?,
                class,
                class.constructor,
                "chat tab constructor: int,String,optional callback",
                &[],
            )?;
        }
    }
    let (Some(player_name), Some(root_name)) = (
        e.unique("player_class_name"),
        e.unique("game_root_class_name"),
    ) else {
        return Ok(());
    };
    let player = classes_named(e, &player_name)
        .next()
        .ok_or_else(|| format!("'{player_name}'"))?;
    let fields = e.fields(player)?;
    let constructor = &index.methods[player.constructor];
    if e.params(constructor)?
        == [
            "String", "String", "Boolean", "Boolean", "int", "int", "Boolean",
        ]
    {
        for seq in e.code(player.constructor)?.windows(3) {
            if seq[0].name != "getlocal_0" || !matches!(seq[2].name, "initproperty" | "setproperty")
            {
                continue;
            }
            let field = member(e, &seq[2])?;
            if seq[1].name == "getlocal_1" && field_kind(&fields, Some(&field)) == Some("String") {
                e.emit(
                    "player_name",
                    field.clone(),
                    player,
                    player.constructor,
                    "Player name assigned from first String constructor parameter",
                    &[seq[2].offset],
                )?;
            }
            if seq[1].name == "getlocal"
                && arg(&seq[1], 0)? == 4
                && field_kind(&fields, Some(&field)) == Some("Boolean")
            {
                e.emit(
                    "is_dead",
                    field,
                    player,
                    player.constructor,
                    "Player life-state argument assigned to Boolean field",
                    &[seq[2].offset],
                )?;
            }
        }
    }
    let root_singleton = e.unique("chat_instance");
    for class in &index.classes {
        for (id, _, method) in declared_methods(e, class)? {
            let Some(&first) = method.params.first() else {
                continue;
            };
            let returns = e.name(method.returns)?;
            if e.name(first)? != "String"
                || (returns != player_name && returns != "*")
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            let code = e.code(id)?;
            let mut matching = false;
            for seq in windows(&code, &["getproperty", "callproperty"]) {
                let field = member(e, &seq[0])?;
                if field_kind(&fields, Some(&field)) == Some("String")
                    && member(e, &seq[1])? == "toLowerCase"
                {
                    e.emit(
                        "player_name",
                        field,
                        class,
                        id,
                        "String -> Player lookup compares lowercased typed player name",
                        &[seq[0].offset],
                    )?;
                    matching = true;
                }
            }
            if !matching {
                continue;
            }
            let root = classes_named(e, &root_name)
                .next()
                .ok_or_else(|| format!("'{root_name}'"))?;
            let root_fields = e.fields(root)?;
            for seq in windows(&code, &["getlex", "getproperty", "getproperty"]) {
                let field = member(e, &seq[2])?;
                if member(e, &seq[0])? == root_name
                    && e.member(&seq[1])? == root_singleton
                    && matches!(
                        field_kind(&root_fields, Some(&field)),
                        Some("flash.utils::Dictionary" | "Array" | "Object")
                    )
                {
                    e.emit(
                        "player_list",
                        field,
                        class,
                        id,
                        "String -> Player lookup enumerates game singleton player collection",
                        &[seq[2].offset],
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn physics_geometry(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let (Some(body_name), Some(vector)) = (e.unique("physics_body_class_name"), e.unique("b2vec2"))
    else {
        return Ok(());
    };
    let body = classes_named(e, &body_name)
        .next()
        .ok_or_else(|| format!("'{body_name}'"))?;
    let fields = e.fields(body)?;
    let mut getters: IndexMap<String, Vec<_>> = IndexMap::new();
    let mut chains = Vec::new();
    for (id, name, method) in method_names(e, body, false)? {
        if !index.bodies.contains_key(&id) {
            continue;
        }
        let code = e.code(id)?;
        if code.iter().map(|op| op.name).eq([
            "getlocal_0",
            "pushscope",
            "getlocal_0",
            "getproperty",
            "returnvalue",
        ]) {
            getters
                .entry(member(e, &code[3])?)
                .or_default()
                .push((id, name.clone()));
        }
        if code.iter().map(|op| op.name).eq([
            "getlocal_0",
            "pushscope",
            "getlocal_0",
            "getproperty",
            "getproperty",
            "returnvalue",
        ]) {
            let first = member(e, &code[3])?;
            let second = member(e, &code[4])?;
            chains.push((id, name.clone(), method, first.clone(), second.clone()));
            let Some(owner) = unique_class(e, field_kind(&fields, Some(&first))) else {
                continue;
            };
            let owner_fields = e.fields(owner)?;
            let vectors = owner_fields
                .values()
                .filter(|(_, kind)| *kind == vector)
                .count();
            if vectors == 3
                && e.name(method.returns)? == "Number"
                && field_kind(&owner_fields, Some(&second)) == Some("Number")
            {
                for (key, value) in [
                    ("physics_sweep_class_name", e.name(owner.name)?),
                    ("body_sweep", first),
                    ("body_angle", second),
                    ("body_get_angle", name),
                ] {
                    e.emit(
                        key,
                        value,
                        body,
                        id,
                        "scalar angle getter through sweep with three typed vectors",
                        &[code[3].offset],
                    )?;
                }
            }
        }
    }
    if let (Some(sweep), Some(force)) = (e.unique("body_sweep"), e.unique("body_apply_force")) {
        for (id, name, _) in method_names(e, body, false)? {
            if name != force {
                continue;
            }
            for seq in windows(&e.code(id)?, &["getproperty", "getproperty"]) {
                if member(e, &seq[0])? == sweep {
                    e.emit(
                        "body_world_center",
                        member(e, &seq[1])?,
                        body,
                        id,
                        "sweep vector used in applied-force lever arm",
                        &[seq[1].offset],
                    )?;
                }
            }
        }
        let center = e.unique("body_world_center");
        for (id, name, method, first, second) in chains {
            if first != sweep || e.name(method.returns)? != vector {
                continue;
            }
            if center.as_deref() == Some(&second) {
                e.emit(
                    "body_get_world_center",
                    name,
                    body,
                    id,
                    "getter of center used in applied-force lever arm",
                    &[],
                )?;
            } else if center.is_some() {
                e.emit(
                    "body_local_center",
                    second,
                    body,
                    id,
                    "other exposed sweep vector is local center",
                    &[],
                )?;
                e.emit(
                    "body_get_local_center",
                    name,
                    body,
                    id,
                    "getter of exposed local sweep center",
                    &[],
                )?;
            }
        }
    }
    let ctor = &index.methods[body.constructor];
    let [_, world_id] = ctor.params.as_slice() else {
        return Ok(());
    };
    let world_name = e.name(*world_id)?;
    let Some(world) = unique_class(e, world_name.as_str()) else {
        return Ok(());
    };
    let mut assignments = Vec::new();
    for seq in windows(&e.code(body.constructor)?, &["getlocal_2", "initproperty"]) {
        let field = member(e, &seq[1])?;
        if field_kind(&fields, Some(&field)) == Some(&world_name) {
            assignments.push((field, seq[1].offset));
        }
    }
    let [(field, offset)] = assignments.as_slice() else {
        return Ok(());
    };
    e.emit(
        "physics_world_class_name",
        world_name,
        body,
        body.constructor,
        "second constructor parameter stored as owning world",
        &[*offset],
    )?;
    e.emit(
        "body_world",
        field.clone(),
        body,
        body.constructor,
        "owning-world-typed field assigned from constructor",
        &[*offset],
    )?;
    for (id, name) in getters.get(field).into_iter().flatten() {
        e.emit(
            "body_get_world",
            name.clone(),
            body,
            *id,
            "getter of owning-world field",
            &[],
        )?;
    }
    let mut args = Vec::new();
    for (position, &param) in index.methods[world.constructor].params.iter().enumerate() {
        if e.name(param)? == vector {
            args.push(position + 1);
        }
    }
    let [argument] = args.as_slice() else {
        return Ok(());
    };
    let world_fields = e.fields(world)?;
    for seq in e.code(world.constructor)?.windows(2) {
        if seq[0].name.starts_with("getlocal")
            && local_register(&seq[0]) == Some(*argument)
            && matches!(seq[1].name, "initproperty" | "setproperty")
        {
            let field = member(e, &seq[1])?;
            if field_kind(&world_fields, Some(&field)) == Some(&vector) {
                e.emit(
                    "world_gravity",
                    field,
                    world,
                    world.constructor,
                    "world vector parameter assigned to gravity field",
                    &[seq[1].offset],
                )?;
            }
        }
    }
    Ok(())
}

fn triplet_loop(
    e: &Extractor<'_, '_>,
    class: &Instance,
    code: &[Instruction],
    vector_local: usize,
    constants: &mut Constants<'_, '_>,
) -> RuleResult<Option<[usize; 3]>> {
    let mut strides = IndexMap::new();
    for (end, op) in code.iter().enumerate().skip(3) {
        if !op.name.starts_with("setlocal")
            || code[end - 1].name != "convert_i"
            || code[end - 2].name != "add"
        {
            continue;
        }
        let Some(register) = local_register(op) else {
            continue;
        };
        for start in end.saturating_sub(12)..end - 2 {
            if code[start].name.starts_with("getlocal")
                && local_register(&code[start]) == Some(register)
                && constants
                    .expression(class, &code[start + 1..end - 2])
                    .equals_i64(3)
            {
                strides.insert(register, code[start].offset);
            }
        }
    }
    for (register, step) in strides {
        let backwards = code.windows(3).find_map(|seq| {
            let [first, _, op] = seq else { return None };
            (op.name == "iflt"
                && first.name.starts_with("getlocal")
                && local_register(first) == Some(register)
                && op
                    .targets
                    .first()
                    .is_some_and(|&target| target < step as i64 && step < op.offset))
            .then_some(op.offset)
        });
        let Some(backwards) = backwards else { continue };
        let mut offsets = [None, None];
        for start in 0..code.len().saturating_sub(4) {
            let (first, index) = (&code[start], &code[start + 1]);
            if !first.name.starts_with("getlocal")
                || local_register(first) != Some(vector_local)
                || !index.name.starts_with("getlocal")
                || local_register(index) != Some(register)
            {
                continue;
            }
            for finish in start + 3..(start + 12).min(code.len() - 1) {
                if code[finish].name != "add" || code[finish + 1].name != "getproperty" {
                    continue;
                }
                let id = arg(&code[finish + 1], 0)?;
                if !e
                    .index
                    .multinames
                    .get(id)
                    .and_then(Option::as_ref)
                    .is_some_and(|name| matches!(name.kind, 27 | 28))
                {
                    continue;
                }
                let value = constants.expression(class, &code[start + 2..finish]);
                for (index, expected) in [1, 2].into_iter().enumerate() {
                    if value.equals_i64(expected) {
                        offsets[index] = Some(code[finish + 1].offset);
                    }
                }
            }
        }
        if let [Some(x), Some(y)] = offsets {
            return Ok(Some([x, y, backwards]));
        }
    }
    Ok(None)
}

pub(super) fn hole_lists(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let (Some(manager), Some(singleton), Some(container), Some(physical), Some(pos_x), Some(pos_y)) = (
        e.unique("map_class_name"),
        e.unique("map_instance"),
        e.unique("obj_container"),
        e.unique("player_physics"),
        e.unique("pos_x"),
        e.unique("pos_y"),
    ) else {
        return Ok(());
    };
    let Some(class) = unique_class(e, manager.as_str()) else {
        return Ok(());
    };
    let class_fields = e.fields(class)?;
    let Some(owner) = unique_class(e, field_kind(&class_fields, Some(&container))) else {
        return Ok(());
    };
    let fields = e.fields(owner)?;
    let mut constants = Constants::new(index);
    for (id, _, method) in declared_methods(e, class)? {
        if !method.params.is_empty()
            || !matches!(e.name(method.returns)?.as_str(), "int" | "Number")
            || !index.bodies.contains_key(&id)
        {
            continue;
        }
        let code = e.code(id)?;
        let reads = code
            .iter()
            .filter(|op| op.name == "getproperty")
            .map(|op| e.member(op))
            .collect::<RuleResult<HashSet<_>>>()?;
        if ![
            Some(physical.clone()),
            Some(pos_x.clone()),
            Some(pos_y.clone()),
            Some("position".to_owned()),
        ]
        .iter()
        .all(|field| reads.contains(field))
            || !has_member(e, &code, &["callproperty"], "sqrt")?
        {
            continue;
        }
        for (path, vector_local, load_offset) in initial_property_loads(e, &code)? {
            let [root, property, field] = path.fields.as_slice() else {
                continue;
            };
            if path.owner != manager || root != &singleton || property != &container {
                continue;
            }
            let Some((slot, _)) = fields.get(field) else {
                continue;
            };
            let Some(Some(kind)) = index.multinames.get(slot_type(slot)?) else {
                continue;
            };
            let MultinameArgs::Generic(base, parameters) = &kind.args else {
                continue;
            };
            let [parameter] = parameters.as_slice() else {
                continue;
            };
            if e.name(*base)? != "__AS3__.vec::Vector" || e.name(*parameter)? != "int" {
                continue;
            }
            if let Some([x, y, backwards]) =
                triplet_loop(e, class, &code, vector_local, &mut constants)?
            {
                e.emit("hole_list", field.clone(), class, id, "nearest-hole distance reads Vector<int> triples with stride 3 and X/Y offsets 1/2", &[load_offset, x, y, backwards])?;
            }
        }
    }
    Ok(())
}

fn transparent_cast(e: &Extractor<'_, '_>, owner: &str, name: &str) -> RuleResult<bool> {
    let Some(class) = unique_class(e, owner) else {
        return Ok(false);
    };
    let methods: Vec<_> = method_names(e, class, true)?
        .into_iter()
        .filter(|(_, current, method)| current == name && method.params.len() == 1)
        .collect();
    let [(id, _, _)] = methods.as_slice() else {
        return Ok(false);
    };
    if !e.index.bodies.contains_key(id) {
        return Ok(false);
    }
    let code = e.code(*id)?;
    let names: Vec<_> = code.iter().map(|op| op.name).collect();
    Ok(matches!(
        names.as_slice(),
        ["getlocal_0", "pushscope", "getlocal_1", "returnvalue"]
            | [
                "getlocal_0",
                "pushscope",
                "getlocal_1",
                "coerce" | "coerce_a",
                "returnvalue"
            ]
    ))
}

#[derive(Clone)]
struct PropertyPath {
    owner: String,
    fields: Vec<String>,
}

fn initial_property_loads(
    e: &Extractor<'_, '_>,
    code: &[Instruction],
) -> RuleResult<Vec<(PropertyPath, usize, usize)>> {
    let mut stack: Vec<Option<PropertyPath>> = Vec::new();
    let mut locals = IndexMap::new();
    let mut loaded = Vec::new();
    for op in code {
        if !op.targets.is_empty()
            || matches!(
                op.name,
                "throw" | "returnvoid" | "returnvalue" | "lookupswitch"
            )
        {
            break;
        }
        match op.name {
            "pushscope" | "pop" => {
                stack.pop();
            }
            "getlex" => stack.push(Some(PropertyPath {
                owner: member(e, op)?,
                fields: Vec::new(),
            })),
            "getproperty" => {
                let id = arg(op, 0)?;
                if e.index
                    .multinames
                    .get(id)
                    .and_then(Option::as_ref)
                    .is_some_and(|name| matches!(name.kind, 17 | 18 | 27 | 28))
                {
                    stack.clear();
                    continue;
                }
                let mut owner = stack.pop().flatten();
                if let Some(ref mut path) = owner {
                    path.fields.push(member(e, op)?);
                }
                stack.push(owner);
            }
            "callproperty" => {
                let count = last_arg(op)?;
                let Some(position) = stack.len().checked_sub(count) else {
                    stack.clear();
                    continue;
                };
                let args = stack.split_off(position);
                let owner = stack.pop().flatten();
                if let (Some(owner), [value]) = (owner, args.as_slice())
                    && owner.fields.is_empty()
                    && transparent_cast(e, &owner.owner, &member(e, op)?)?
                {
                    stack.push(value.clone());
                } else {
                    stack.push(None);
                }
            }
            "coerce" | "coerce_a" => {}
            "dup" => stack.push(stack.last().cloned().flatten()),
            name if name.starts_with("getlocal") => {
                stack.push(locals.get(&local_register(op)).cloned().flatten())
            }
            name if name.starts_with("setlocal") => {
                let value = stack.pop().flatten();
                let register = local_register(op);
                locals.insert(register, value.clone());
                if let (Some(path), Some(register)) = (value, register) {
                    loaded.push((path, register, op.offset));
                }
            }
            name if name.starts_with("push") => stack.push(None),
            _ => stack.clear(),
        }
    }
    Ok(loaded)
}
