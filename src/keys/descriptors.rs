//! Supplemental descriptors inferred from native bytecode and types.

use std::collections::{HashMap, HashSet};

use crate::abc::Instance;
use crate::instructions::Instruction;

use super::casting::{controller_fields, field_at};
use super::components::unique_class;
use super::families::{has_member, last_arg, member, windows};
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg, integer};

pub(super) type Existing = HashSet<String>;

pub(super) fn emit(e: &mut Extractor<'_, '_>, existing: &Existing, binding: (&str, String), owner: &Instance, method: usize, evidence: (&str, &[usize])) -> RuleResult {
    if !existing.contains(binding.0) {
        e.emit(binding.0, binding.1, owner, method, evidence.0, evidence.1)?;
    }
    Ok(())
}

fn spaced(code: &[Instruction], positions: &[(usize, &str)]) -> bool {
    positions.iter().all(|&(index, name)| code.get(index).is_some_and(|op| op.name == name))
}

fn declared_static(e: &Extractor<'_, '_>, class: &Instance, name: &str) -> RuleResult<bool> {
    for item in &class.static_traits {
        if e.name(item.name)? == name { return Ok(true); }
    }
    Ok(false)
}

pub(super) fn descriptors(e: &mut Extractor<'_, '_>) -> RuleResult {
    let existing = e.result.values.keys().cloned().collect::<Existing>();
    let packet = unique_class(e, e.unique("packet_out_class_name").as_deref());
    let channel = unique_class(e, e.unique("chat_channel_class_name").as_deref());
    let chat_tab = e.unique("chat_class_name2");
    let chat_instance = e.unique("chat_instance");
    let timer = e.unique("timer_class_name");
    let frame = e.unique("frame_loop_class_name");
    let player = e.unique("player_class_name");
    let player_name = e.unique("player_name");
    let root = unique_class(e, e.unique("game_root_class_name").as_deref());
    let actor = unique_class(e, player.as_deref());
    let root_fields = root.map(|root| controller_fields(e, root)).transpose()?.unwrap_or_default();
    let mut shared = HashMap::new();
    if let Some(actor) = actor {
        for (field, (_, kind)) in e.fields(actor)? {
            if e.index.class_names.contains_key(kind.as_bytes()) && field_at(&root_fields, Some(&field)) == Some(kind.as_str()) {
                shared.insert(field, kind);
            }
        }
    }
    if let Some(packet) = packet {
        let buffers: Vec<_> = e.fields(packet)?.into_iter().filter_map(|(field, (_, kind))| (kind == "flash.utils::ByteArray").then_some(field)).collect();
        if let [field] = buffers.as_slice() {
            emit(e, &existing, ("sonar_bytes", field.clone()), packet, packet.constructor, ("legacy name of unique ByteArray storage on native outgoing packet builder", &[]))?;
        }
    }
    let mut all_fields = None;
    for owner in &e.index.classes {
        let fields = controller_fields(e, owner)?;
        let owner_name = e.name(owner.name)?;
        for (id, name, method) in all_methods(e, owner)? {
            let Some(body) = e.index.bodies.get(&id) else { continue; };
            let code = e.code(id)?;
            let params = e.params(method)?;
            if chat_tab.as_deref() == Some(owner_name.as_str()) && params == ["String", "Boolean"] && method.optional == [(10, 10)] && e.name(method.returns)? == "void"
                && let Some(chat_instance) = chat_instance.as_deref()
                && has_member(e, &code, &["getproperty"], chat_instance)? && code.iter().filter(|op| op.name == "callpropvoid").count() >= 2
            { emit(e, &existing, ("chat_message2", name.clone()), owner, id, ("native chat-tab String/Boolean=false message entry dispatches to chat singleton", &[]))?; }
            if root.is_some() && actor.is_some() {
                for seq in windows(&code, &["iftrue", "getlocal", "getproperty", "callpropvoid"]) {
                    let field = member(e, &seq[2])?;
                    let Some(target) = unique_class(e, shared.get(&field).map(String::as_str)) else { continue; };
                    let method_name = member(e, &seq[3])?;
                    if last_arg(&seq[3])? == 0 && all_methods(e, target)?.iter().any(|(_, name, method)| name == &method_name && method.params.len() == method.optional.len()) {
                        emit(e, &existing, ("physics_state", field), owner, id, ("zero-argument lifecycle call on state component shared by native game root and Player", &[seq[2].offset]))?;
                    }
                }
            }
            if let Some(channel) = channel && e.unique("chat_channel_by_kind").as_deref() == Some(name.as_str()) {
                let channel_name = e.name(channel.name)?;
                let fields = e.fields(channel)?;
                for seq in windows(&code, &["callproperty", "coerce", "setlocal", "getlocal", "getlex", "getproperty", "setproperty"]) {
                    let field = member(e, &seq[6])?;
                    if e.member(&seq[0])? == e.unique("chat_channel_create") && member(e, &seq[1])? == channel_name
                        && arg(&seq[2], 0)? == arg(&seq[3], 0)? && field_at(&fields, Some(&field)) == Some("Boolean")
                    { emit(e, &existing, ("chat_channel_visible", field), owner, id, ("freshly created channel receives Boolean immediately on the exact factory result local", &[seq[6].offset]))?; }
                }
            }
            let flow: Vec<_> = code.iter().filter(|op| !matches!(op.name, "convert_b" | "coerce_b")).collect();
            let guard = ["getlocal_0", "getproperty", "iffalse", "getlex", "getproperty"];
            for seq in flow.windows(guard.len()).filter(|seq| seq.iter().map(|op| op.name).eq(guard)) {
                if e.member(seq[1])? == player_name
                    && let Some(target) = unique_class(e, e.member(seq[3])?.as_deref())
                    && let Some(singleton) = e.member(seq[4])? && Some(&singleton) == chat_instance.as_ref()
                    && declared_static(e, target, &singleton)?
                { emit(e, &existing, ("ui_scoreboard_class_name", e.name(target.name)?), owner, id, ("name-guarded display metadata reaches native UI singleton", &[seq[3].offset]))?; }
            }
            for seq in windows(&code, &["getlex", "getproperty", "iffalse", "findpropstrict"]) {
                let target = e.member(&seq[0])?;
                let field = member(e, &seq[1])?;
                if target == timer && member(e, &seq[3])? == "Error" && let Some(target) = unique_class(e, target.as_deref())
                    && controller_fields(e, target)?.contains_key(&field)
                { emit(e, &existing, ("timer_instance", field), owner, id, ("declared timer owner initialization guard before native Error construction", &[seq[1].offset]))?; }
            }
            if player.as_deref() == Some(owner_name.as_str()) {
                for seq in windows(&code, &guard) {
                    if e.member(&seq[1])? == player_name && let Some(target) = unique_class(e, e.member(&seq[3])?.as_deref())
                        && let Some(singleton) = e.member(&seq[4])? && Some(&singleton) == chat_instance.as_ref()
                        && declared_static(e, target, &singleton)?
                    { emit(e, &existing, ("ui_scoreboard_class_name", e.name(target.name)?), owner, id, ("Player name guard reaches a declared native UI singleton", &[seq[3].offset]))?; }
                }
            }
            for (i, op) in code.iter().enumerate().skip(2) {
                if op.name != "getlex" || e.member(op)? != frame || code[i-1].name != "iffalse" || code[i-2].name != "greaterthan" { continue; }
                for j in i..(i + 10).min(code.len()) {
                    if code[j].name != "setproperty" { continue; }
                    for later in &code[j + 1..(j + 6).min(code.len())] {
                        if e.member(later)?.as_deref() == Some("msgAntitriche") {
                            emit(e, &existing, ("new_check", member(e, &code[j])?), owner, id, ("legacy descriptor of state store preceding native diagnostic message dispatch", &[code[j].offset]))?;
                            break;
                        }
                    }
                }
            }
            if let Some(packet) = packet && params == ["int", "int", "int"] && method.returns == packet.name {
                let mut header = false;
                for op in &*code {
                    let value = match op.name { "pushint" => i64::from(e.index.ints[arg(op, 0)?]), "pushshort" => integer(op, 0)?, _ => continue };
                    if value == (149 << 8) | 8 { header = true; }
                }
                if header && has_member(e, &code, &["constructprop"], &e.name(packet.name)?)? {
                    emit(e, &existing, ("sonar_make", name), owner, id, ("three-int packet factory constructs packet builder with public protocol header 149/8", &[]))?;
                    emit(e, &existing, ("sonar_factory_class_name", owner_name.clone()), owner, id, ("owner of protocol-identified three-int packet factory", &[]))?;
                }
            }
            if spaced(&code, &[(0,"getlocal_0"),(1,"pushscope"),(2,"getlocal_0"),(3,"getlocal_1"),(9,"equals"),(10,"setlocal_2"),(11,"getlocal_2"),(15,"pop"),(16,"getlex")])
                && let Some(target) = unique_class(e, e.member(&code[16])?.as_deref())
            { emit(e, &existing, ("CSync_class_name", e.name(target.name)?), owner, id, ("legacy synchronization descriptor: cached equality result and conditional static state owner", &[code[16].offset]))?; }
            let sync = spaced(&code, &[(0,"getlocal_0"),(1,"pushscope"),(24,"pushnull"),(31,"pushnull"),(40,"getproperty"),(48,"getlocal_0")]);
            let check = spaced(&code, &[(0,"getlocal_0"),(1,"pushscope"),(2,"getlocal_1"),(15,"getlocal_1"),(17,"setproperty"),(20,"returnvoid")]);
            if sync || check {
                if all_fields.is_none() {
                    let mut indexed = HashMap::<String, HashSet<String>>::new();
                    for class in &e.index.classes {
                        for (field, (_, kind)) in controller_fields(e, class)? { indexed.entry(field).or_default().insert(kind); }
                    }
                    all_fields = Some(indexed);
                }
                if let Some(indexed) = &all_fields {
                    if sync {
                        let field = member(e, &code[40])?;
                        if indexed.contains_key(&field) { emit(e, &existing, ("Synchroniseur", field), owner, id, ("legacy synchronizer descriptor with two nullable locals and declared state read", &[code[40].offset]))?; }
                    }
                    if check {
                        let field = member(e, &code[17])?;
                        if indexed.get(&field).is_some_and(|kinds| kinds.contains("int") || kinds.contains("uint")) { emit(e, &existing, ("check_id", field), owner, id, ("legacy integer state setter descriptor with declared numeric receiver field", &[code[17].offset]))?; }
                    }
                }
            }
            let optional = !method.optional.is_empty() && body.max_stack == 3 && body.locals == 4
                && spaced(&code, &[(0,"getlocal_0"),(1,"pushscope"),(4,"dup"),(5,"setlocal_3"),(6,"getlocal_0"),(7,"getproperty")]);
            let linked = spaced(&code, &[(0,"getlocal_0"),(1,"pushscope"),(5,"setlocal_3"),(6,"getlocal_0"),(9,"getlocal_3"),(10,"getlocal_0"),(11,"getproperty")]);
            let closure = method.flags & 2 != 0 && spaced(&code,&[(0,"getlocal_0"),(1,"pushscope"),(2,"newactivation"),(3,"dup"),(4,"setlocal_2"),(5,"pushscope"),(15,"getlocal_1"),(17,"getlocal_0"),(19,"initproperty"),(20,"getlocal_0"),(22,"initproperty"),(23,"getlocal_0")]);
            for (enabled, key, pos, reason) in [(optional,"socket_name3",7,"optional native accessor duplicates local value and reads declared instance state"),
                (linked,"socket69",11,"legacy native state accessor links local_3 producer and consumer"),
                (closure,"tfm_instance1",19,"closure-backed native instance initialization descriptor"), (closure,"tfm_instance2",22,"closure-backed native instance initialization descriptor")] {
                if !enabled { continue; }
                let field = member(e, &code[pos])?;
                if fields.contains_key(&field) { emit(e, &existing, (key, field), owner, id, (reason, &[code[pos].offset]))?; }
            }
            if params.is_empty() {
                for seq in windows(&code[..code.len().min(20)], &["pushnull", "coerce", "setlocal_1", "getlex", "getproperty", "iffalse", "findpropstrict", "getlex"]) {
                    let field = member(e, &seq[4])?;
                    if let Some(target) = unique_class(e, e.member(&seq[3])?.as_deref()) && controller_fields(e, target)?.contains_key(&field) {
                        emit(e, &existing, ("checker_class_name", e.name(target.name)?), owner, id, ("nullable local initialization followed by declared static state guard", &[seq[3].offset]))?;
                    }
                }
                if method.flags & 4 != 0 && body.max_stack == 7 {
                    for seq in windows(&code[..code.len().min(5)], &["getlocal_0", "pushscope", "getlocal_0", "getproperty"]) {
                        let field = member(e, &seq[3])?;
                        if matches!(field_at(&fields, Some(&field)), Some("Array" | "Object" | "flash.utils::Dictionary")) {
                            emit(e, &existing, ("packet_keys_array", field), owner, id, ("legacy rest-dispatch collection descriptor; identifies storage, not numeric encryption key values", &[seq[3].offset]))?;
                        }
                    }
                }
            }
            for seq in windows(&code, &["callpropvoid", "findproperty"]) {
                let field = member(e, &seq[1])?;
                if member(e, &seq[0])? == "ecriture" && last_arg(&seq[0])? == 1 && fields.contains_key(&field) {
                    emit(e, &existing, ("cipher", field), owner, id, ("declared state property immediately following native ecriture(ByteArray) dispatch", &[seq[1].offset]))?;
                }
            }
        }
    }
    if let Some(checker) = unique_class(e, e.unique("checker_class_name").as_deref()) { checker_descriptors(e, &existing, checker)?; }
    Ok(())
}

fn checker_descriptors(e: &mut Extractor<'_, '_>, existing: &Existing, checker: &Instance) -> RuleResult {
    let fields = controller_fields(e, checker)?;
    let name = e.name(checker.name)?;
    for (id, _, method) in all_methods(e, checker)? {
        if !e.index.bodies.contains_key(&id) || e.params(method)? != ["int"] { continue; }
        let code = e.code(id)?;
        let mut writes = Vec::new();
        let mut zero = false;
        for op in &*code {
            if matches!(op.name,"setproperty" | "initproperty") {
                let field = member(e, op)?;
                if matches!(field_at(&fields, Some(&field)), Some("int" | "uint")) { writes.push((field, op.offset)); }
            }
            if op.name == "callproperty" && last_arg(op)? == 0 { zero = true; }
        }
        if let [(field, offset)] = writes.as_slice() && code.iter().any(|op| op.name == "getlocal_1")
            && (code.iter().any(|op| op.name == "multiply") || (zero && code.iter().any(|op| op.name == "add")))
        { emit(e, existing, ("check_id", field.clone()), checker, id, ("single-int native state setter stores its transformed input in a declared integer field", &[*offset]))?; }
    }
    for owner in &e.index.classes {
        for (id, _, _) in all_methods(e, owner)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            let code = e.code(id)?;
            for seq in code.windows(8) {
                if !spaced(seq, &[(0,"multiply"),(1,"convert_i"),(3,"getlex"),(4,"getproperty"),(5,"iffalse"),(6,"getlex"),(7,"getproperty")])
                    || member(e, &seq[3])? != name || member(e, &seq[6])? != name { continue; }
                let field = member(e, &seq[7])?;
                if field_at(&fields, Some(&field)) == Some("Boolean") {
                    emit(e, existing, ("check_pos", field), owner, id, ("declared Boolean state read after transformed integer and native state guard", &[seq[7].offset]))?;
                }
            }
        }
    }
    Ok(())
}
