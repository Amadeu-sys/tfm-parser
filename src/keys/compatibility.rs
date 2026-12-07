//! Legacy names backed by the current file's typed structural evidence.

use std::collections::HashSet;

use crate::abc::Instance;

use super::casting::{controller_fields, field_at};
use super::components::unique_class;
use super::constants::Constants;
use super::descriptors::{Existing, emit};
use super::families::{has_member, last_arg, local_register, member, windows};
use super::widgets::all_methods;
use super::world_objects::coerced_locals;
use super::{Extractor, RuleResult};

pub(super) fn compatibility(e: &mut Extractor<'_, '_>) -> RuleResult {
    let existing: Existing = e.result.values.keys().cloned().collect();
    let root = unique_class(e, e.unique("game_root_class_name").as_deref());
    let player = unique_class(e, e.unique("player_class_name").as_deref());
    let utility = unique_class(e, e.unique("shaman_handler_class_name").as_deref());
    if let Some(root) = root { chat(e, &existing, root)?; }
    if let (Some(player), Some(utility)) = (player, utility) { motion_guards(e, &existing, player, utility)?; }
    if let (Some(root), Some(player)) = (root, player) {
        let fields = controller_fields(e, root)?;
        let player_name = e.name(player.name)?;
        let root_name = e.name(root.name)?;
        if let Some(local) = e.unique("player") && field_at(&fields, Some(&local)) == Some(&player_name) {
            emit(e, &existing, ("player_instance", local), root, root.constructor, ("compatibility name for verified typed local Player field", &[]))?;
        }
        if let Some(instance) = e.unique("chat_instance") && field_at(&fields, Some(&instance)) == Some(&root_name) {
            for (key, value, reason) in [
                ("interface_class_name", &root_name, "compatibility name for verified native game interface root"),
                ("interface_instance", &instance, "compatibility name for self-typed native interface singleton"),
                ("AFKc_class_name", &root_name, "legacy compatibility name for native game MovieClip singleton owner"),
                ("x_btnValider_2", &instance, "legacy compatibility name of generic native singleton property, not a button-state field"),
            ] { emit(e, &existing, (key, value.clone()), root, root.constructor, (reason, &[]))?; }
        }
        for (id, name, method) in all_methods(e, root)? {
            if e.params(method)? == ["flash.events::Event", "String", "Boolean"] && e.name(method.returns)? == "void" {
                emit(e, &existing, ("event_main_socket_close", name), root, id, ("native root connection-close callback takes Event plus optional message and flag", &[]))?;
            }
        }
    }
    if let Some(packet) = unique_class(e, e.unique("packet_out_class_name").as_deref()) {
        let flags: Vec<_> = e.fields(packet)?.into_iter().filter_map(|(field, (_, kind))| (kind == "Boolean").then_some(field)).collect();
        if let [flag] = flags.as_slice() {
            emit(e, &existing, ("cipher", flag.clone()), packet, packet.constructor, ("unique Boolean mode flag on native outgoing packet builder", &[]))?;
        }
    }
    if let Some(player) = player { player_lifecycle(e, &existing, player)?; }
    if let Some(frame) = unique_class(e, e.unique("frame_loop_class_name").as_deref()) {
        let name = e.name(frame.name)?;
        if e.unique("move_class_name").as_deref() == Some(&name) {
            emit(e, &existing, ("anti_cheat_class_name", name), frame, frame.constructor, ("legacy class name for verified frame/movement state owner; passive symbol only", &[]))?;
        }
        if let Some(field) = e.unique("new_check") && controller_fields(e, frame)?.contains_key(&field) {
            emit(e, &existing, ("anti_cheat_code", field), frame, frame.initializer, ("legacy name for previously identified diagnostic state field; no behavior change", &[]))?;
        }
    }
    if let (Some(player), Some(utility)) = (player, utility) { utility_roles(e, &existing, player, utility)?; }
    Ok(())
}

fn chat(e: &mut Extractor<'_, '_>, existing: &Existing, root: &Instance) -> RuleResult {
    let root_name = e.name(root.name)?;
    let singleton = e.unique("chat_instance");
    for owner in &e.index.classes {
        for (id, _, _) in all_methods(e, owner)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            for seq in windows(&e.code(id)?, &["getlex", "getlex", "getproperty", "getproperty", "setproperty"]) {
                if member(e, &seq[0])? != "tribulle::ProxyTribulle" || member(e, &seq[4])? != "x_messageChat"
                    || member(e, &seq[1])? != root_name || e.member(&seq[2])? != singleton { continue; }
                let entry = member(e, &seq[3])?;
                for (_, name, signature) in all_methods(e, root)? {
                    if name == entry && e.params(signature)? == ["String", "String", "Boolean", "String", "String", "String"] {
                        emit(e, existing, ("chat_message", name), owner, id, ("public Tribulle chat callback is bound to typed native six-argument message entry", &[seq[3].offset]))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn motion_guards(e: &mut Extractor<'_, '_>, existing: &Existing, player: &Instance, utility: &Instance) -> RuleResult {
    let fields = e.fields(player)?;
    let shaman = e.unique("player_is_shaman");
    let player_name = e.name(player.name)?;
    let utility_name = e.name(utility.name)?;
    let mut role_writes = HashSet::new();
    if let Some(shaman) = &shaman {
        for (id, _, method) in all_methods(e, player)? {
            if !e.index.bodies.contains_key(&id) || e.params(method)? != ["Boolean", "int", "Boolean"] { continue; }
            let code = e.code(id)?;
            if !has_member(e, &code, &["setproperty", "initproperty"], shaman)? { continue; }
            for op in code.iter().filter(|op| matches!(op.name, "setproperty" | "initproperty")) {
                let field = member(e, op)?;
                if &field != shaman && field_at(&fields, Some(&field)) == Some("Boolean") { role_writes.insert(field); }
            }
        }
    }
    let methods = all_methods(e, utility)?;
    let mut zero = HashSet::new();
    for (id, name, method) in &methods {
        if !e.index.bodies.contains_key(id) { continue; }
        if method.params.is_empty() && e.name(method.returns)? == "void" { zero.insert(name.clone()); }
        if e.params(method)? != [player_name.as_str(), "Number"] { continue; }
        for seq in windows(&e.code(*id)?, &["getlocal_1", "getproperty", "iftrue", "getlocal_1", "getproperty", "iftrue"]) {
            let field = member(e, &seq[4])?;
            if role_writes.contains(&field) {
                emit(e, existing, ("is_static", field), utility, *id, ("typed Player motion guard reads Boolean also reset by native role/appearance setter", &[seq[4].offset]))?;
            }
        }
    }
    let mut constants = Constants::new(e.index);
    for (id, _, method) in methods {
        if !e.index.bodies.contains_key(&id) || e.params(method)? != ["int"] { continue; }
        for seq in windows(&e.code(id)?, &["getlocal_1", "getlex", "getproperty", "ifne", "getlex", "callpropvoid"]) {
            let Some(keyboard) = unique_class(e, e.member(&seq[1])?.as_deref()) else { continue; };
            let target = member(e, &seq[5])?;
            if member(e, &seq[4])? != utility_name || !zero.contains(&target) || last_arg(&seq[5])? != 0 { continue; }
            let mut value = constants.expression(utility, &seq[1..3]);
            if value.as_f64().is_none() {
                let field = member(e, &seq[2])?;
                for init in [keyboard.initializer, keyboard.constructor] {
                    if !e.index.bodies.contains_key(&init) { continue; }
                    let code = e.code(init)?;
                    for (pos, op) in code.iter().enumerate() {
                        if !matches!(op.name, "initproperty" | "setproperty") || member(e, op)? != field { continue; }
                        for width in [1, 3] {
                            let candidate = constants.expression(keyboard, &code[pos.saturating_sub(width)..pos]);
                            if candidate.as_f64().is_some() { value = candidate; }
                        }
                    }
                }
            }
            if value.equals_i64(38) {
                emit(e, existing, ("jump_caller_method", target), utility, id, ("native integer key dispatcher calls zero-argument utility entry for UP (38)", &[seq[5].offset]))?;
            }
        }
    }
    Ok(())
}

fn player_lifecycle(e: &mut Extractor<'_, '_>, existing: &Existing, player: &Instance) -> RuleResult {
    let fields = e.fields(player)?;
    let player_name = e.name(player.name)?;
    for (target, source) in [("moving_right", "player_moving_right"), ("moving_left", "player_moving_left")] {
        if let Some(value) = e.unique(source) && field_at(&fields, Some(&value)) == Some("Boolean") {
            emit(e, existing, (target, value), player, player.constructor, ("compatibility name for serialized Boolean movement flag", &[]))?;
        }
    }
    for owner in &e.index.classes {
        for (id, _, method) in all_methods(e, owner)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            let code = e.code(id)?;
            let mut registers = coerced_locals(e, &code, &player_name)?;
            registers.extend(method.params.iter().enumerate().filter_map(|(i, &kind)| (kind == player.name).then_some(i + 1)));
            if registers.is_empty() { continue; }
            let flow: Vec<_> = code.iter().filter(|op| !matches!(op.name, "convert_b" | "coerce_b")).collect();
            for seq in flow.windows(6) {
                if !seq[0].name.starts_with("getlocal") || !seq[3].name.starts_with("getlocal")
                    || [seq[1].name, seq[2].name, seq[4].name, seq[5].name] != ["getproperty", "iftrue", "getproperty", "callpropvoid"] { continue; }
                let Some(register) = local_register(seq[0]) else { continue; };
                let field = member(e, seq[4])?;
                let Some(target) = unique_class(e, field_at(&fields, Some(&field))) else { continue; };
                if !registers.contains(&register) || local_register(seq[3]) != Some(register) || e.member(seq[1])? != e.unique("player_name") || last_arg(seq[5])? != 0 { continue; }
                let name = member(e, seq[5])?;
                if all_methods(e, target)?.iter().any(|(_, candidate, signature)| candidate == &name && signature.params.len() == signature.optional.len()) {
                    emit(e, existing, ("physics_state", field), owner, id, ("typed Player name guard calls zero-argument lifecycle component on the same local register", &[seq[4].offset]))?;
                }
            }
        }
    }
    Ok(())
}

fn utility_roles(e: &mut Extractor<'_, '_>, existing: &Existing, player: &Instance, utility: &Instance) -> RuleResult {
    let player_name = e.name(player.name)?;
    emit(e, existing, ("player_utils_class_name", e.name(utility.name)?), utility, utility.constructor, ("compatibility name for verified Player movement utility owner", &[]))?;
    let jump = e.unique("jump");
    let timestamp = e.unique("jump_timestamp");
    let methods = all_methods(e, utility)?;
    let mut stampers = HashSet::new();
    if let Some(timestamp) = timestamp {
        for (id, name, method) in &methods {
            if e.params(method)? != [player_name.as_str()] || !e.index.bodies.contains_key(id) { continue; }
            let code = e.code(*id)?;
            let mut timer = false;
            for op in &*code { if e.member(op)?.as_deref() == Some("flash.utils::getTimer") { timer = true; break; } }
            if timer && has_member(e, &code, &["setproperty", "initproperty"], &timestamp)? { stampers.insert(name.clone()); }
        }
    }
    for (id, name, method) in &methods {
        if !method.params.is_empty() || !e.index.bodies.contains_key(id) { continue; }
        let code = e.code(*id)?;
        let calls = ["callproperty", "callpropvoid"];
        if let Some(jump) = &jump && has_member(e, &code, &calls, jump)? {
            emit(e, existing, ("jump_caller_method", name.clone()), utility, *id, ("zero-argument movement utility entry invokes identified native Player jump", &[]))?;
        }
        for op in code.iter().filter(|op| calls.contains(&op.name)) {
            if stampers.contains(&member(e, op)?) {
                emit(e, existing, ("jump_caller_method", name.clone()), utility, *id, ("zero-argument native input entry calls typed Player jump-timestamp helper", &[]))?;
                break;
            }
        }
    }
    if let (Some(info), Some(singleton)) = (unique_class(e, e.unique("mouse_info_class_name").as_deref()), e.unique("mouse_info_instance")) {
        let info_name = e.name(info.name)?;
        let fields = e.fields(info)?;
        let speed_methods = [e.unique("change_player_speed1"), e.unique("change_player_speed2")];
        for (id, name, _) in methods {
            if !speed_methods.iter().flatten().any(|speed| speed == &name) || !e.index.bodies.contains_key(&id) { continue; }
            for seq in windows(&e.code(id)?, &["getlex", "getproperty", "getproperty", "multiply"]) {
                let field = member(e, &seq[2])?;
                if member(e, &seq[0])? == info_name && member(e, &seq[1])? == singleton && field_at(&fields, Some(&field)) == Some("Number") {
                    emit(e, existing, ("mouse_speed", field), utility, id, ("native horizontal movement multiplies by Number field of verified mouse-info singleton", &[seq[2].offset]))?;
                }
            }
        }
    }
    Ok(())
}
