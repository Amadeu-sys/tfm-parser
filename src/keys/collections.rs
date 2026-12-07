use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use crate::abc::Instance;

use super::components::unique_class;
use super::families::{has_member, last_arg, local_register, member, windows};
use super::widgets::all_methods;
use super::{Extractor, RuleResult, slot_type};

pub(super) fn collections(e: &mut Extractor<'_, '_>) -> RuleResult {
    if let (Some(button), Some(state)) = (unique_class(e, e.unique("ui_button_class_name").as_deref()), e.unique("set_button_state")) {
        for (_, name, method) in all_methods(e, button)? {
            if name == state && e.params(method)? == ["Boolean"] {
                e.emit("x_btnValider_class_name", e.name(button.name)?, button, button.constructor, "legacy button-class alias of the verified native Boolean-state button type", &[])?;
                break;
            }
        }
    }
    if let (Some(chat), Some(text)) = (unique_class(e, e.unique("chat_class_name").as_deref()), e.unique("chat_text_field")) {
        for (id, name, method) in all_methods(e, chat)? {
            if !e.index.bodies.contains_key(&id) || e.params(method)? != ["flash.events::Event"] { continue; }
            let code = e.code(id)?;
            let mut calls = HashSet::new();
            for op in code.iter().filter(|op| op.name == "callproperty") {
                calls.insert(member(e, op)?.rsplit("::").next().unwrap_or_default().to_owned());
            }
            if has_member(e, &code, &["getproperty"], &text)? && has_member(e, &code, &["getproperty"], "text")?
                && ["charAt", "substr", "split", "toLowerCase"].into_iter().all(|name| calls.contains(name))
            {
                e.emit("event_chat_text", name, chat, id, "Event handler in verified chat controller reads native input and tokenizes command prefix, arguments and command name", &[])?;
            }
        }
    }
    if let Some(player) = unique_class(e, e.unique("player_class_name").as_deref()) { player_collections(e, player)?; }
    password_ui(e)?;
    if let Some(scene) = unique_class(e, e.unique("CheeHoleC").as_deref()) && e.index.bodies.contains_key(&scene.constructor) {
        let fields = e.fields(scene)?;
        let code = e.code(scene.constructor)?;
        let mut cached = HashSet::new();
        for seq in windows(&code, &["getlocal", "getlex", "getproperty", "setproperty"]) {
            if member(e, &seq[3])? == "cacheAsBitmap" { cached.insert(local_register(&seq[0])); }
        }
        for seq in windows(&code, &["getlocal_0", "getproperty", "iftrue", "getlocal_0", "getlocal", "initproperty"]) {
            let field = member(e, &seq[1])?;
            if field == member(e, &seq[5])? && fields.get(&field).is_some_and(|(_, kind)| kind == "flash.display::MovieClip")
                && cached.contains(&local_register(&seq[4]))
            { e.emit("ClipFromage", field, scene, scene.constructor, "scene constructor lazily stores the same MovieClip local whose bitmap cache it configures", &[seq[5].offset])?; }
        }
    }
    if let (Some(name), Some(singleton)) = (e.unique("player_name"), e.unique("chat_instance")) {
        player_list(e, &name, &singleton)?;
    }
    Ok(())
}

fn player_collections(e: &mut Extractor<'_, '_>, player: &Instance) -> RuleResult {
    let fields = e.fields(player)?;
    let field_kind = |field: &str| fields.get(field).map(|(_, kind)| kind.as_str());
    let mine = e.unique("is_self_player");
    let player_name = e.name(player.name)?;
    for owner in &e.index.classes {
        for (id, _, method) in all_methods(e, owner)? {
            if !e.index.bodies.contains_key(&id) || method.params.is_empty() { continue; }
            let code = e.code(id)?;
            if e.params(method)? == [player_name.as_str(), "int"] && e.name(method.returns)? == "void"
                && let Some(bitmap) = e.unique("player_bitmap")
            {
                for seq in windows(&code[..code.len().min(14)], &["getlocal_1", "getlocal_2", "setproperty", "getlocal_1", "callpropvoid"]) {
                    let field = member(e, &seq[2])?;
                    let refresh = member(e, &seq[4])?;
                    if !matches!(field_kind(&field), Some("int" | "uint")) || last_arg(&seq[4])? != 0 { continue; }
                    for (refresh_id, name, signature) in all_methods(e, player)? {
                        if name != refresh || !signature.params.is_empty() || !e.index.bodies.contains_key(&refresh_id) { continue; }
                        let reads = e.code(refresh_id)?;
                        if has_member(e, &reads, &["getproperty"], &field)? && has_member(e, &reads, &["getproperty"], &bitmap)? {
                            e.emit("player_cheese", field.clone(), owner, id, "Player/int counter setter immediately invokes Player refresh consuming the same counter and avatar bitmap", &[seq[2].offset])?;
                        }
                    }
                }
            }
            if method.returns != player.name { continue; }
            let Some(metadata) = unique_class(e, e.name(method.params[0])?.as_str()) else { continue; };
            let source_fields = e.fields(metadata)?;
            let mut constructed = HashSet::new();
            for seq in code.windows(3) {
                if seq[0].name == "constructprop" && seq[1].name == "coerce" && seq[2].name.starts_with("setlocal")
                    && member(e, &seq[0])? == player_name && member(e, &seq[1])? == player_name
                { constructed.insert(local_register(&seq[2])); }
            }
            for seq in code.windows(7) {
                if !seq[0].name.starts_with("getlocal") || !seq[4].name.starts_with("getlocal")
                    || [seq[1].name, seq[2].name, seq[3].name, seq[5].name, seq[6].name] != ["getlocal_1", "getproperty", "setproperty", "getproperty", "iffalse"] { continue; }
                let register = local_register(&seq[0]);
                if !constructed.contains(&register) || local_register(&seq[4]) != register || e.member(&seq[5])? != mine { continue; }
                let target = member(e, &seq[3])?;
                let source = member(e, &seq[2])?;
                if matches!(field_kind(&target), Some("int" | "uint")) && source_fields.get(&source).is_some_and(|(_, kind)| matches!(kind.as_str(), "int" | "uint")) {
                    e.emit("player_id2", target, owner, id, "fresh Player receives typed metadata identifier immediately before its own identity gate", &[seq[3].offset])?;
                }
            }
            let flow: Vec<_> = code.iter().filter(|op| !matches!(op.name, "convert_b" | "coerce_b")).collect();
            for seq in flow.windows(6).filter(|seq| seq.iter().map(|op| op.name).eq(["getlocal", "getproperty", "iftrue", "getlocal", "getproperty", "callpropvoid"])) {
                let register = local_register(seq[0]);
                let field = member(e, seq[4])?;
                let Some(component) = unique_class(e, field_kind(&field)) else { continue; };
                if !constructed.contains(&register) || local_register(seq[3]) != register || e.member(seq[1])? != e.unique("player_name") || last_arg(seq[5])? != 0 { continue; }
                let cleanup = member(e, seq[5])?;
                if all_methods(e, component)?.into_iter().filter(|(_, name, method)| name == &cleanup && method.params.is_empty()).count() == 1 {
                    e.emit("physics_state", field, owner, id, "fresh Player name guard invokes zero-argument cleanup on this declared lifecycle component", &[seq[4].offset])?;
                }
            }
        }
    }
    Ok(())
}

fn password_ui(e: &mut Extractor<'_, '_>) -> RuleResult {
    let mut uses = IndexMap::<(usize, String), [Option<usize>; 2]>::new();
    for owner in &e.index.classes {
        let declared = e.fields(owner)?;
        for (id, _, signature) in all_methods(e, owner)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            let params = e.params(signature)?;
            let slot = if params == ["String"] { 0 } else if params == ["flash.events::Event"] { 1 } else { continue; };
            for seq in windows(&e.code(id)?, &["getlocal_0", "getproperty", "getlex", "getproperty", "setproperty"]) {
                let field = member(e, &seq[1])?;
                if member(e, &seq[4])? == "displayAsPassword" && declared.get(&field).is_some_and(|(_, kind)| kind == "flash.text::TextField") {
                    uses.entry((owner.name, field)).or_default()[slot] = Some(id);
                }
            }
        }
    }
    for ((owner, field), values) in uses {
        let [Some(id), Some(_)] = values else { continue; };
        let Some(owner) = unique_class(e, e.name(owner)?.as_str()) else { continue; };
        e.emit("x_pass", field.clone(), owner, id, "native TextField password masking controlled by both String state setter and Event handler", &[])?;
        password_controls(e, owner, &field)?;
    }
    Ok(())
}

fn password_controls(e: &mut Extractor<'_, '_>, owner: &Instance, field: &str) -> RuleResult {
    let fields = e.fields(owner)?;
    let declared = |field: &str, kind: &str| fields.get(field).is_some_and(|(_, actual)| actual == kind);
    let movie_clip = "flash.display::MovieClip";
    let mut parents = HashMap::<String, HashSet<String>>::new();
    let mut attached = HashSet::new();
    let mut callbacks = HashSet::new();
    for (id, name, method) in all_methods(e, owner)? {
        if !e.index.bodies.contains_key(&id) { continue; }
        let code = e.code(id)?;
        for (pattern, cast) in [(&["getlocal_0", "getlocal_0", "getproperty", "getproperty", "coerce", "initproperty"][..], true), (&["getlocal_0", "getlocal_0", "getproperty", "getproperty", "initproperty"][..], false)] {
            for seq in windows(&code, pattern) {
                let parent = member(e, &seq[2])?;
                let child = member(e, &seq[seq.len()-1])?;
                if declared(&parent, movie_clip) && declared(&child, movie_clip) && (!cast || member(e, &seq[4])? == movie_clip) {
                    parents.entry(parent).or_default().insert(child);
                }
            }
        }
        for first in ["getlocal_0", "findpropstrict"] {
            for seq in windows(&code, &[first, "getlocal_0", "getproperty", "callpropvoid"]) {
                if member(e, &seq[3])? == "addChild" && last_arg(&seq[3])? == 1 && (first == "getlocal_0" || member(e, &seq[0])? == "addChild") {
                    attached.insert(member(e, &seq[2])?);
                }
            }
        }
        let params = e.params(method)?;
        if params == ["flash.events::Event"] || params == ["flash.events::MouseEvent"] {
            let mut reads = HashSet::new();
            for seq in windows(&code, &["getlocal_0", "getproperty", "getproperty"]) {
                let field = member(e, &seq[1])?;
                if member(e, &seq[2])? == "text" && declared(&field, "flash.text::TextField") { reads.insert(field); }
            }
            if reads.contains(field) && reads.len() >= 2 { callbacks.insert(name); }
        }
    }
    let roots: Vec<_> = parents.into_iter().filter(|(parent, children)| children.len() >= 2 && attached.contains(parent)).map(|(parent, _)| parent).collect();
    if let [root] = roots.as_slice() {
        e.emit("login_screen", root.clone(), owner, owner.constructor, "password UI attaches a unique MovieClip root supplying multiple typed child controls", &[])?;
    }
    for (id, _, _) in all_methods(e, owner)? {
        if !e.index.bodies.contains_key(&id) { continue; }
        for seq in windows(&e.code(id)?, &["getlocal_0", "getproperty", "getlex", "getproperty", "getlocal_0", "getproperty", "callpropvoid"]) {
            let control = member(e, &seq[1])?;
            if declared(&control, movie_clip) && member(e, &seq[2])? == "flash.events::MouseEvent"
                && matches!(member(e, &seq[3])?.as_str(), "CLICK" | "MOUSE_DOWN" | "MOUSE_UP") && callbacks.contains(&member(e, &seq[5])?)
                && member(e, &seq[6])? == "addEventListener" && last_arg(&seq[6])? == 2
            { e.emit("x_btnValider", control, owner, id, "native password UI click control invokes Event handler reading password and another text input", &[seq[1].offset])?; }
        }
    }
    Ok(())
}

fn player_list(e: &mut Extractor<'_, '_>, name: &str, singleton: &str) -> RuleResult {
    for owner in &e.index.classes {
        for (id, _, method) in all_methods(e, owner)? {
            let Some(first) = method.params.first() else { continue; };
            if !e.index.bodies.contains_key(&id) || e.name(*first)? != "String" { continue; }
            let code = e.code(id)?;
            let mut compares = false;
            for seq in windows(&code, &["getproperty", "callproperty"]) {
                if member(e, &seq[0])? == name && member(e, &seq[1])?.rsplit("::").next() == Some("toLowerCase") { compares = true; break; }
            }
            if !compares { continue; }
            for seq in windows(&code, &["getlex", "getproperty", "getproperty", "coerce_a"]) {
                let Some(target) = unique_class(e, e.member(&seq[0])?.as_deref()) else { continue; };
                if member(e, &seq[1])? != singleton { continue; }
                let mut typed = false;
                for entry in target.static_traits.iter().filter(|entry| matches!(entry.kind, 0 | 6)) {
                    if slot_type(entry)? == target.name && e.name(entry.name)? == singleton { typed = true; break; }
                }
                let field = member(e, &seq[2])?;
                if typed && e.fields(target)?.get(&field).is_some_and(|(_, kind)| matches!(kind.as_str(), "Object" | "Array" | "flash.utils::Dictionary")) {
                    e.emit("player_list", field, owner, id, "String lookup enumerates typed singleton collection and compares native player names case-insensitively", &[seq[2].offset])?;
                }
            }
        }
    }
    Ok(())
}
