//! Typed collision, appearance, input and chat declarations.

use std::collections::HashSet;

use crate::abc::{Instance, MultinameArgs};

use super::families::{
    declared_methods, field_kind, generic_base, has_member, last_arg, local_register, member,
    method_names, windows,
};
use super::widgets::field_type;
use super::{Extractor, RuleResult, arg, slot_type};

pub(super) fn unique_class<'a, 'name>(
    e: &Extractor<'a, '_>,
    name: impl Into<Option<&'name str>>,
) -> Option<&'a Instance> {
    let name = name.into()?;
    let [id] = e.index.class_names.get(name.as_bytes())?.as_slice() else {
        return None;
    };
    e.index.classes.get(*id)
}

pub(super) fn inherits(e: &Extractor<'_, '_>, name: Option<&str>, base: &str) -> RuleResult<bool> {
    let mut current = name.map(str::to_owned);
    let mut seen = HashSet::new();
    while let Some(name) = current {
        if name == base {
            return Ok(true);
        }
        if !seen.insert(name.clone()) {
            break;
        }
        let native_parent = match name.as_str() {
            "flash.display::MovieClip" => Some("flash.display::Sprite"),
            "flash.display::Sprite" | "flash.display::Loader" | "flash.display::Stage" => {
                Some("flash.display::DisplayObjectContainer")
            }
            "flash.display::DisplayObjectContainer"
            | "flash.display::SimpleButton"
            | "flash.text::TextField" => Some("flash.display::InteractiveObject"),
            "flash.display::InteractiveObject"
            | "flash.display::Bitmap"
            | "flash.display::Shape"
            | "flash.media::Video" => Some("flash.display::DisplayObject"),
            _ => None,
        };
        current = if let Some(parent) = native_parent {
            Some(parent.to_owned())
        } else {
            unique_class(e, name.as_str())
                .map(|class| e.name(class.parent))
                .transpose()?
        };
    }
    Ok(false)
}

pub(super) fn native_inputs(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let mut candidates = Vec::new();
    for class in &index.classes {
        let ctor = &index.methods[class.constructor];
        if e.params(ctor)? != ["int", "int", "Boolean"]
            || !index.bodies.contains_key(&class.constructor)
        {
            continue;
        }
        let fields = e.fields(class)?;
        for seq in windows(
            &e.code(class.constructor)?,
            &[
                "getlocal_0",
                "getproperty",
                "getlex",
                "getproperty",
                "setproperty",
            ],
        ) {
            let field = member(e, &seq[1])?;
            if !inherits(
                e,
                field_kind(&fields, Some(&field)),
                "flash.text::TextField",
            )? || [
                member(e, &seq[2])?,
                member(e, &seq[3])?,
                member(e, &seq[4])?,
            ] != ["flash.text::TextFieldType", "INPUT", "type"]
            {
                continue;
            }
            candidates.push((class, field, seq[4].offset));
            e.emit(
                "ui_input_class_name",
                e.name(class.name)?,
                class,
                class.constructor,
                "int,int,Boolean reusable control sets its declared TextField to native INPUT",
                &[seq[4].offset],
            )?;
        }
    }
    let [(class, field, offset)] = candidates.as_slice() else {
        return Ok(());
    };
    e.emit(
        "ui_input_text_field",
        field.clone(),
        class,
        class.constructor,
        "declared TextField configured as native INPUT",
        &[*offset],
    )?;
    for (id, name, method) in method_names(e, class, false)? {
        if e.params(method)? != ["String"] || !index.bodies.contains_key(&id) {
            continue;
        }
        for seq in windows(
            &e.code(id)?,
            &["getlocal_0", "getproperty", "getlocal_1", "setproperty"],
        ) {
            if member(e, &seq[1])? == *field && member(e, &seq[3])? == "text" {
                e.emit(
                    "ui_input_set_text",
                    name.clone(),
                    class,
                    id,
                    "String argument assigned to native input text",
                    &[seq[3].offset],
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn collisions(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let Some(body_name) = e.unique("physics_body_class_name") else {
        return Ok(());
    };
    let Some(body) = unique_class(e, body_name.as_str()) else {
        return Ok(());
    };
    let mut fixtures = Vec::new();
    for (field, (_, kind)) in e.fields(body)? {
        let Some(class) = unique_class(e, kind.as_str()) else {
            continue;
        };
        let fields = e.fields(class)?;
        let types: HashSet<_> = fields.values().map(|(_, kind)| kind.as_str()).collect();
        if types.contains(body_name.as_str()) && types.contains("flash.display::DisplayObject") {
            fixtures.push(class);
            e.emit(
                "body_fixture",
                field,
                body,
                body.constructor,
                "fixture-typed field links body to its display object",
                &[],
            )?;
        }
    }
    if let [fixture] = fixtures.as_slice() {
        let fields = e.fields(fixture)?;
        let fixture_name = e.name(fixture.name)?;
        for (field, (_, kind)) in &fields {
            if kind == "flash.display::DisplayObject" {
                e.emit(
                    "fixture_display",
                    field.clone(),
                    fixture,
                    fixture.constructor,
                    "fixture field declared as native DisplayObject",
                    &[],
                )?;
            }
            if kind == &fixture_name {
                e.emit(
                    "fixture_next",
                    field.clone(),
                    fixture,
                    fixture.constructor,
                    "self-typed next pointer in fixture linked list",
                    &[],
                )?;
            }
        }
        if let Some(manager) = unique_class(e, e.unique("map_class_name").as_deref()) {
            for (id, _, method) in declared_methods(e, manager)? {
                if method.params.len() != 1 || e.name(method.returns)? != body_name {
                    continue;
                }
                let argument = e.name(method.params[0])?;
                for (field, (_, kind)) in &fields {
                    if *kind == argument && unique_class(e, kind.as_str()).is_some() {
                        e.emit(
                            "fixture_template",
                            field.clone(),
                            manager,
                            id,
                            "fixture template type is accepted by map body creation",
                            &[],
                        )?;
                    }
                }
            }
            let template_field = e.unique("fixture_template");
            if let Some(template) = unique_class(e, field_kind(&fields, template_field.as_deref()))
            {
                let ctor = &index.methods[template.constructor];
                if let Some(&first) = ctor.params.first()
                    && e.name(first)? == "int"
                    && index.bodies.contains_key(&template.constructor)
                {
                    for seq in windows(
                        &e.code(template.constructor)?,
                        &["getlocal_1", "initproperty"],
                    ) {
                        e.emit(
                            "terrain_kind",
                            member(e, &seq[1])?,
                            template,
                            template.constructor,
                            "first int template parameter initializes ground material",
                            &[seq[1].offset],
                        )?;
                    }
                }
            }
        }
    }
    if let (Some(world), Some(manager)) = (
        e.unique("physics_world_class_name"),
        unique_class(e, e.unique("map_class_name").as_deref()),
    ) {
        for (field, (_, kind)) in e.fields(manager)? {
            if kind == world {
                e.emit(
                    "map_world",
                    field,
                    manager,
                    manager.constructor,
                    "map field declared as the identified physics world",
                    &[],
                )?;
            }
        }
    }
    let mut current = unique_class(e, e.unique("ui_element_class_name").as_deref());
    let mut seen = HashSet::new();
    while let Some(element) = current {
        if !seen.insert(element.name) {
            break;
        }
        let mut rectangles = HashSet::new();
        for (id, _, _) in method_names(e, element, false)? {
            if !index.bodies.contains_key(&id) {
                continue;
            }
            for seq in windows(
                &e.code(id)?,
                &[
                    "getlocal_0",
                    "getproperty",
                    "getlocal_0",
                    "getproperty",
                    "callpropvoid",
                ],
            ) {
                if member(e, &seq[4])? == "drawRect" && last_arg(&seq[4])? == 4 {
                    rectangles.insert([member(e, &seq[1])?, member(e, &seq[3])?]);
                }
            }
        }
        let ctor = &index.methods[element.constructor];
        if e.params(ctor)? == ["int", "int"] && index.bodies.contains_key(&element.constructor) {
            let code = e.code(element.constructor)?;
            for (component, register, key) in [(0, 1, "terrain_width"), (1, 2, "terrain_height")] {
                for seq in code.windows(2) {
                    if seq[0].name.starts_with("getlocal")
                        && local_register(&seq[0]) == Some(register)
                        && matches!(seq[1].name, "initproperty" | "setproperty")
                    {
                        let field = member(e, &seq[1])?;
                        if rectangles.iter().any(|pair| pair[component] == field) {
                            e.emit(
                                key,
                                field,
                                element,
                                element.constructor,
                                "constructor dimension used in native drawRect",
                                &[seq[1].offset],
                            )?;
                        }
                    }
                }
            }
        }
        current = unique_class(e, e.name(element.parent)?.as_str());
    }
    for (alias, source) in [("terrain_x", "pos_x"), ("terrain_y", "pos_y")] {
        if let Some(value) = e.unique(source) {
            e.emit(
                alias,
                value,
                body,
                body.constructor,
                "terrain geometry uses the identified vector component",
                &[],
            )?;
        }
    }
    Ok(())
}

pub(super) fn appearance(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    for class in &index.classes {
        let owner = e.name(class.name)?;
        for (id, name, method) in declared_methods(e, class)? {
            if e.params(method)?
                == [
                    "String",
                    "flash.utils::Dictionary",
                    "Boolean",
                    "Boolean",
                    "Boolean",
                ]
                && e.name(method.returns)? == owner
            {
                e.emit(
                    "look_parse",
                    name,
                    class,
                    id,
                    "String/dictionary/three-Boolean appearance parser returns its model",
                    &[],
                )?;
                e.emit(
                    "look_model_class_name",
                    owner.clone(),
                    class,
                    id,
                    "owner and return type of appearance parser",
                    &[],
                )?;
            }
        }
    }
    let Some(model_name) = e.unique("look_model_class_name") else {
        return Ok(());
    };
    let Some(model) = unique_class(e, model_name.as_str()) else {
        return Ok(());
    };
    for (id, name, method) in method_names(e, model, false)? {
        if e.params(method)? == ["Function"]
            && e.name(method.returns)? == "flash.display::MovieClip"
        {
            e.emit(
                "look_preview",
                name,
                model,
                id,
                "appearance preview returns MovieClip with callback argument",
                &[],
            )?;
        }
    }
    for owner in &index.classes {
        let owner_name = e.name(owner.name)?;
        let mut types: HashSet<_> = e
            .fields(owner)?
            .into_values()
            .map(|(_, kind)| kind)
            .collect();
        for member in owner
            .static_traits
            .iter()
            .filter(|member| matches!(member.kind, 0 | 6))
        {
            types.insert(e.name(slot_type(member)?)?);
        }
        if !types.contains(&model_name) || !types.contains(&owner_name) {
            continue;
        }
        let methods = declared_methods(e, owner)?;
        let mut setup = false;
        for (_, _, method) in &methods {
            let bases = method
                .params
                .iter()
                .map(|&id| generic_base(e, id))
                .collect::<RuleResult<Vec<_>>>()?;
            if bases == ["__AS3__.vec::Vector", "flash.utils::Dictionary"] {
                setup = true;
                break;
            }
        }
        if !setup {
            continue;
        }
        for (id, name, method) in methods {
            if e.params(method)? != ["Boolean"]
                || !method.optional.is_empty()
                || e.name(method.returns)? != "void"
                || !index.bodies.contains_key(&id)
            {
                continue;
            }
            let code = e.code(id)?;
            if !has_member(e, &code, &["getlex"], &owner_name)? {
                continue;
            }
            for op in code.iter().filter(|op| op.name == "construct") {
                if arg(op, 0)? == 0 {
                    e.emit(
                        "dressing_class_name",
                        owner_name.clone(),
                        owner,
                        id,
                        "self-typed dressing singleton has look model and Vector/dictionary setup",
                        &[],
                    )?;
                    e.emit(
                        "dressing_open",
                        name,
                        owner,
                        id,
                        "Boolean dressing show method constructs singleton on demand",
                        &[],
                    )?;
                    break;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn chat_channels(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let Some(class) = unique_class(e, e.unique("chat_class_name").as_deref()) else {
        return Ok(());
    };
    let mut creators = Vec::new();
    for (id, name, method) in method_names(e, class, false)? {
        if e.params(method)? == ["String", "String", "int"]
            && index
                .class_names
                .contains_key(e.name(method.returns)?.as_bytes())
        {
            e.emit(
                "chat_channel_create",
                name.clone(),
                class,
                id,
                "channel factory takes label, identifier and integer flags",
                &[],
            )?;
            creators.push((id, name, method));
        }
    }
    let [(create_id, create_name, creator)] = creators.as_slice() else {
        return Ok(());
    };
    let channel_name = e.name(creator.returns)?;
    let Some(channel) = unique_class(e, channel_name.as_str()) else {
        return Ok(());
    };
    let channel_fields = e.fields(channel)?;
    let fields = e.fields(class)?;
    e.emit(
        "chat_channel_class_name",
        channel_name.clone(),
        class,
        *create_id,
        "declared return type of chat channel factory",
        &[],
    )?;
    let mut selected = Vec::new();
    let mut by_kind = Vec::new();
    for (id, name, method) in method_names(e, class, false)? {
        let params = e.params(method)?;
        let key = if params == [&channel_name, &channel_name, "Boolean"] {
            selected.push(id);
            Some("chat_channel_select")
        } else if params == [&channel_name, "Boolean", "Boolean"] {
            Some("chat_channel_refresh")
        } else if params
            == [
                &channel_name,
                "String",
                "String",
                "int",
                "int",
                "String",
                "String",
                "String",
            ]
        {
            Some("chat_channel_append")
        } else {
            None
        };
        if let Some(key) = key {
            e.emit(
                key,
                name.clone(),
                class,
                id,
                &format!("typed chat channel operation {key}"),
                &[],
            )?;
        }
        if params.len() == 3
            && params[1..] == ["String", "String"]
            && !matches!(params[0].as_str(), "String" | "int")
            && e.name(method.returns)? == channel_name
        {
            by_kind.push((id, params[0].clone()));
            e.emit(
                "chat_channel_by_kind",
                name,
                class,
                id,
                "channel resolver takes a kind plus two optional strings",
                &[],
            )?;
        }
    }
    if index.bodies.contains_key(create_id) {
        for pair in e.code(*create_id)?.windows(3) {
            if pair[0].name != "getproperty"
                || !pair[1].name.starts_with("getlocal")
                || pair[2].name != "callpropvoid"
            {
                continue;
            }
            let field = member(e, &pair[0])?;
            let Some((slot, _)) = fields.get(&field) else {
                continue;
            };
            let type_id = slot_type(slot)?;
            if member(e, &pair[2])?.rsplit("::").next() == Some("push")
                && let Some(Some(multiname)) = index.multinames.get(type_id)
                && let MultinameArgs::Generic(_, args) = &multiname.args
                && let [parameter] = args.as_slice()
                && generic_base(e, type_id)? == "__AS3__.vec::Vector"
                && e.name(*parameter)? == channel_name
            {
                e.emit(
                    "chat_channels",
                    field,
                    class,
                    *create_id,
                    "new channel is pushed into Vector<Channel> independent of local register",
                    &[pair[0].offset],
                )?;
            }
        }
    }
    for id in selected {
        if !index.bodies.contains_key(&id) {
            continue;
        }
        for pair in e.code(id)?.windows(2) {
            if pair[0].name == "getlocal_1"
                && matches!(pair[1].name, "initproperty" | "setproperty")
            {
                let field = member(e, &pair[1])?;
                if field_kind(&fields, Some(&field)) == Some(&channel_name) {
                    e.emit(
                        "chat_selected",
                        field,
                        class,
                        id,
                        "selected channel field assigned from selection argument",
                        &[pair[1].offset],
                    )?;
                }
            }
        }
    }
    if index.bodies.contains_key(&class.constructor) {
        for seq in windows(
            &e.code(class.constructor)?,
            &["callproperty", "initproperty"],
        ) {
            if member(e, &seq[0])? == *create_name {
                e.emit(
                    "chat_all",
                    member(e, &seq[1])?,
                    class,
                    class.constructor,
                    "aggregate channel initialized directly from channel factory",
                    &[seq[1].offset],
                )?;
            }
        }
    }
    for (id, name, method) in method_names(e, channel, false)? {
        if e.params(method)? != [channel_name.as_str()] || e.name(method.returns)? != "void" {
            continue;
        }
        e.emit(
            "chat_channel_merge",
            name,
            channel,
            id,
            "channel merge takes another channel of the same type",
            &[],
        )?;
        if !index.bodies.contains_key(&id) {
            continue;
        }
        for seq in windows(&e.code(id)?, &["getlocal_1", "getproperty", "getproperty"]) {
            let field = member(e, &seq[1])?;
            if let Some((slot, _)) = channel_fields.get(&field)
                && member(e, &seq[2])? == "length"
                && generic_base(e, slot_type(slot)?)? == "__AS3__.vec::Vector"
            {
                e.emit(
                    "chat_message_list",
                    field,
                    channel,
                    id,
                    "merge iterates message vector belonging to another channel",
                    &[seq[1].offset],
                )?;
            }
        }
    }
    if index.bodies.contains_key(&channel.constructor) {
        for seq in windows(
            &e.code(channel.constructor)?,
            &["getlocal_1", "initproperty"],
        ) {
            let field = member(e, &seq[1])?;
            if field_kind(&channel_fields, Some(&field)) == Some("String") {
                e.emit(
                    "chat_channel_label",
                    field,
                    channel,
                    channel.constructor,
                    "first String constructor argument initializes channel label",
                    &[seq[1].offset],
                )?;
            }
        }
    }
    for (id, kind) in by_kind {
        e.emit(
            "chat_kind_class_name",
            kind.clone(),
            class,
            id,
            "kind type declared in channel resolver signature",
            &[],
        )?;
        if !index.bodies.contains_key(&id) {
            continue;
        }
        let code = e.code(id)?;
        for seq in windows(&code, &["getlocal_1", "getlex", "getproperty", "equals"]) {
            if member(e, &seq[1])? == kind {
                e.emit(
                    "chat_kind_server",
                    member(e, &seq[2])?,
                    class,
                    id,
                    "special server kind compared against resolver argument",
                    &[seq[2].offset],
                )?;
            }
        }
        let mut visible = HashSet::new();
        for op in code
            .iter()
            .filter(|op| matches!(op.name, "setproperty" | "initproperty"))
        {
            let name = member(e, op)?;
            if field_type(e, channel, &name)?.as_deref() == Some("Boolean")
                || (name == "visible"
                    && inherits(e, Some(&channel_name), "flash.display::DisplayObject")?)
            {
                visible.insert(name);
            }
        }
        if visible.len() == 1
            && let Some(name) = visible.into_iter().next()
        {
            e.emit(
                "chat_channel_visible",
                name,
                class,
                id,
                "only Boolean channel field written by kind resolver",
                &[],
            )?;
        }
        for op in code.iter().filter(|op| op.name == "callpropvoid") {
            if last_arg(op)? == 0 {
                e.emit(
                    "chat_channel_navigation",
                    member(e, op)?,
                    class,
                    id,
                    "zero-argument navigation callback in channel-kind resolver",
                    &[op.offset],
                )?;
            }
        }
    }
    Ok(())
}
