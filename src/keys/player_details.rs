use std::collections::HashSet;

use super::components::unique_class;
use super::families::{defaults, has_member, last_arg, member, windows};
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg};

pub(super) fn player_details(e: &mut Extractor<'_, '_>) -> RuleResult {
    let Some(player) = unique_class(e, e.unique("player_class_name").as_deref()) else { return Ok(()); };
    let player_name = e.name(player.name)?;
    let fields = e.fields(player)?;
    for class in &e.index.classes {
        for (id, name, method) in all_methods(e, class)? {
            if !e.index.bodies.contains_key(&id) { continue; }
            let params = e.params(method)?;
            let returns = e.name(method.returns)?;
            let code = e.code(id)?;
            let field_kind = |name: &str| fields.get(name).map(|(_, kind)| kind.as_str());
            if !params.is_empty() && returns == player_name {
                let mut constructed = HashSet::new();
                for seq in windows(&code, &["constructprop", "coerce", "setlocal"]) {
                    if member(e, &seq[0])? == player_name && member(e, &seq[1])? == player_name { constructed.insert(arg(&seq[2], 0)?); }
                }
                for seq in windows(&code, &["getlocal", "getlocal_1", "getproperty", "setproperty"]) {
                    let field = member(e, &seq[3])?;
                    if constructed.contains(&arg(&seq[0], 0)?) && e.member(&seq[2])? == e.unique("player_id")
                        && matches!(field_kind(&field), Some("int" | "uint"))
                    { e.emit("player_id2", field, class, id, "fresh Player receives integer identifier copied from typed metadata argument", &[seq[3].offset])?; }
                }
            }
            if params.first() == Some(&player_name) {
                for seq in windows(&code, &["getlex", "getlocal_1", "getproperty", "callproperty"]) {
                    let field = member(e, &seq[2])?;
                    if member(e, &seq[0])? == "Math" && member(e, &seq[3])? == "abs" && last_arg(&seq[3])? == 1
                        && matches!(field_kind(&field), Some("int" | "uint"))
                    { e.emit("player_id", field, class, id, "integer identifier read from typed Player argument and normalized by Math.abs", &[seq[2].offset])?; }
                }
                if params == [player_name.as_str()] && returns == "void" {
                    for seq in windows(&code, &["getlocal_1", "findpropstrict", "callproperty", "setproperty", "returnvoid"]) {
                        let field = member(e, &seq[3])?;
                        if member(e, &seq[1])? == "flash.utils::getTimer" && member(e, &seq[2])? == "flash.utils::getTimer"
                            && last_arg(&seq[2])? == 0 && matches!(field_kind(&field), Some("int" | "uint" | "Number"))
                        { e.emit("jump_timestamp", field, class, id, "native getTimer result assigned to typed Player timestamp", &[seq[3].offset])?; }
                    }
                }
            }
            if std::ptr::eq(class, player) && params == ["Number"] && defaults(e.index, method)? == [1.into()] && returns == "void"
                && has_member(e, &code, &["setproperty", "initproperty"], "scaleX")? && has_member(e, &code, &["setproperty", "initproperty"], "scaleY")?
            { e.emit("set_mouseSize", name, class, id, "Player Number=1 setter updates both native display scales", &[])?; }
            if params == [player_name.as_str(), "int"] && returns == "void" && let Some(definition) = e.unique("get_definition")
                && has_member(e, &code, &["callproperty"], &definition)?
            {
                for seq in windows(&code[..code.len().min(14)], &["getlocal_1", "getlocal_2", "setproperty"]) {
                    let field = member(e, &seq[2])?;
                    if matches!(field_kind(&field), Some("int" | "uint")) {
                        e.emit("player_cheese", field, class, id, "typed Player/int visual update stores cheese count before native MovieClip resource creation", &[seq[2].offset])?;
                    }
                }
            }
        }
    }
    let (Some(player_name), Some(dead)) = (e.unique("player_name"), e.unique("is_dead")) else { return Ok(()); };
    for class in &e.index.classes {
        let fields = e.fields(class)?;
        if !fields.contains_key(&player_name) || !fields.contains_key(&dead) { continue; }
        for (id, _, method) in all_methods(e, class)? {
            if e.params(method)? != ["flash.utils::ByteArray"] || !e.index.bodies.contains_key(&id) { continue; }
            let mut reads = Vec::new();
            for seq in windows(&e.code(id)?, &["getlocal_0", "getlocal_1", "callproperty", "initproperty"]) {
                if last_arg(&seq[2])? == 0 { reads.push((member(e, &seq[2])?, member(e, &seq[3])?, seq[3].offset)); }
            }
            for rows in reads.windows(4) {
                if rows.iter().map(|(call, _, _)| call.as_str()).eq(["readShort", "readByte", "readByte", "readUTF"])
                    && fields.get(&rows[0].1).is_some_and(|(_, kind)| matches!(kind.as_str(), "int" | "uint"))
                { e.emit("player_title", rows[0].1.clone(), class, id, "title id precedes two title attributes and UTF player metadata", &[rows[0].2])?; }
            }
            let mut previous_boolean = None;
            for (call, field, offset) in &reads {
                if field == &dead && let Some((previous, offset)) = previous_boolean {
                    e.emit("player_is_shaman", previous, class, id, "Boolean player metadata immediately preceding the life-state read", &[offset])?;
                }
                if call == "readBoolean" && fields.get(field).is_some_and(|(_, kind)| kind == "Boolean") {
                    previous_boolean = Some((field.as_str(), *offset));
                }
            }
        }
    }
    Ok(())
}
