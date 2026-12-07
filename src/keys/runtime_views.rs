//! Structural evidence for display, per-frame state and player identity.

use std::collections::BTreeSet;

use super::casting::{field_at, has_member, slot_names};
use super::components::{inherits, unique_class};
use super::constants::Constants;
use super::families::{local_register, method_names, windows};
use super::widgets::{all_methods, field_type};
use super::{Extractor, RuleResult, arg};
use crate::abc::TraitData;

pub fn runtime_views(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let player_name = e.unique("player_class_name");
    let manager_name = e.unique("map_class_name");
    let root_name = e.unique("game_root_class_name");
    let manager = unique_class(e, manager_name.as_deref());
    let root = unique_class(e, root_name.as_deref());
    if let (Some(player_name), Some(player)) = (
        player_name.as_deref(),
        unique_class(e, player_name.as_deref()),
    ) {
        let fields = e.fields(player)?;
        let mut constants = Constants::new(index);
        for (mid, _, method) in method_names(e, player, false)? {
            if e.params(method)? != ["Boolean", "int", "Boolean"]
                || !index.bodies.contains_key(&mid)
            {
                continue;
            }
            let code = e.code(mid)?;
            let guarded = windows(
                &code,
                &["getlocal_0", "getproperty", "getlocal_1", "equals"],
            )
            .map(|seq| e.member(&seq[1]))
            .collect::<RuleResult<BTreeSet<_>>>()?;
            let first = windows(&code, &["getlocal_0", "getlocal_1", "initproperty"])
                .map(|seq| e.member(&seq[2]))
                .collect::<RuleResult<BTreeSet<_>>>()?;
            let cached = windows(&code, &["getlocal_0", "getlocal_2", "initproperty"])
                .map(|seq| e.member(&seq[2]))
                .collect::<RuleResult<BTreeSet<_>>>()?;
            let flags: Vec<_> = first
                .intersection(&guarded)
                .filter(|field| field_at(&fields, field.as_deref()) == Some("Boolean"))
                .collect();
            let [Some(flag)] = flags.as_slice() else {
                continue;
            };
            if cached
                .iter()
                .filter(|field| matches!(field_at(&fields, field.as_deref()), Some("int" | "uint")))
                .count()
                != 1
            {
                continue;
            }
            let written = code
                .iter()
                .filter(|op| matches!(op.name, "initproperty" | "setproperty"))
                .map(|op| e.member(op))
                .collect::<RuleResult<BTreeSet<_>>>()?;
            let written: BTreeSet<_> = written
                .into_iter()
                .flatten()
                .filter(|field| field_at(&fields, Some(field)) == Some("Boolean"))
                .collect();
            if written.len() != 2 {
                continue;
            }
            e.emit("player_is_shaman", flag.clone(), player, mid, "Boolean/int/Boolean role setter caches role and integer appearance, with equality guard on its role argument", &[])?;
            for seq in windows(
                &code,
                &["getlocal_0", "getlex", "getproperty", "initproperty"],
            ) {
                let Some(field) = e.member(&seq[3])? else {
                    continue;
                };
                if field != *flag
                    && written.contains(&field)
                    && constants.expression(player, &seq[1..3]).equals_i64(0)
                {
                    e.emit(
                        "is_static",
                        field,
                        player,
                        mid,
                        "sole other Boolean reset to false by native role/appearance setter",
                        &[seq[3].offset],
                    )?;
                }
            }
        }
        let ctor = &index.methods[player.constructor];
        if e.params(ctor)?
            == [
                "String", "String", "Boolean", "Boolean", "int", "int", "Boolean",
            ]
        {
            let code = e.code(player.constructor)?;
            let initializers = windows(&code, &["getlocal_0", "getlocal_3", "callpropvoid"])
                .map(|seq| e.member(&seq[2]))
                .collect::<RuleResult<BTreeSet<_>>>()?;
            let mut ancestor = Some(player);
            let mut seen = BTreeSet::new();
            while let Some(current) = ancestor {
                if !seen.insert(current.name) {
                    break;
                }
                for (mid, name, method) in method_names(e, current, false)? {
                    if !initializers.contains(&Some(name))
                        || e.params(method)? != ["Boolean"]
                        || !index.bodies.contains_key(&mid)
                    {
                        continue;
                    }
                    let code = e.code(mid)?;
                    for seq in windows(&code, &["getlocal_0", "getlocal_1", "initproperty"]) {
                        let Some(field) = e.member(&seq[2])? else {
                            continue;
                        };
                        if field_type(e, player, &field)?.as_deref() == Some("Boolean") {
                            e.emit("player_is_shaman", field, current, mid, "constructor passes shaman Boolean to inherited initializer which stores it on Player", &[seq[2].offset])?;
                        }
                    }
                }
                ancestor = unique_class(e, e.name(current.parent)?.as_str());
            }
        }
        for owner in &index.classes {
            for (mid, _, _) in all_methods(e, owner)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let code = e.code(mid)?;
                let mut constructed = BTreeSet::new();
                for seq in code.windows(3) {
                    if seq[0].name == "constructprop"
                        && e.member(&seq[0])?.as_deref() == Some(player_name)
                        && seq[1].name == "coerce"
                        && e.member(&seq[1])?.as_deref() == Some(player_name)
                        && seq[2].name.starts_with("setlocal")
                    {
                        constructed.insert(local_register(&seq[2]));
                    }
                }
                if constructed.is_empty() {
                    continue;
                }
                for (pattern, owner_pos, field_pos, reason) in [
                    (
                        [
                            "getlocal",
                            "getlocal",
                            "getlex",
                            "getproperty",
                            "equals",
                            "setproperty",
                        ],
                        2,
                        3,
                        "freshly constructed Player receives Boolean result of numeric identity comparison",
                    ),
                    (
                        [
                            "getlocal",
                            "getlex",
                            "getproperty",
                            "getlocal",
                            "equals",
                            "setproperty",
                        ],
                        1,
                        2,
                        "freshly constructed Player receives commuted numeric identity comparison",
                    ),
                ] {
                    for seq in windows(&code, &pattern) {
                        if !constructed.contains(&local_register(&seq[0])) {
                            continue;
                        }
                        let Some(field) = e.member(&seq[5])? else {
                            continue;
                        };
                        if field_at(&fields, Some(&field)) != Some("Boolean") {
                            continue;
                        }
                        let identity = e.member(&seq[owner_pos])?;
                        let Some(identity) = unique_class(e, identity.as_deref()) else {
                            continue;
                        };
                        let identifier = e.member(&seq[field_pos])?;
                        for entry in &identity.static_traits {
                            let TraitData::Slot { type_name, .. } = entry.data else {
                                continue;
                            };
                            if identifier.as_deref() == Some(&e.name(entry.name)?)
                                && matches!(e.name(type_name)?.as_str(), "int" | "uint")
                            {
                                e.emit(
                                    "is_self_player",
                                    field.clone(),
                                    owner,
                                    mid,
                                    reason,
                                    &[seq[5].offset],
                                )?;
                                break;
                            }
                        }
                    }
                }
            }
        }
        for (mid, _, method) in method_names(e, player, false)? {
            if e.params(method)? != ["Boolean"] || !index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            if !has_member(e, &code, &["setproperty"], "scaleX")? {
                continue;
            }
            for seq in windows(&code, &["getlocal_0", "getproperty", "getproperty"]) {
                let Some(bitmap) = e.member(&seq[1])? else {
                    continue;
                };
                if e.member(&seq[2])?.as_deref() == Some("scaleX")
                    && inherits(
                        e,
                        field_type(e, player, &bitmap)?.as_deref(),
                        "flash.display::DisplayObject",
                    )?
                {
                    e.emit("player_bitmap", bitmap, player, mid, "Boolean direction routine mirrors this declared display object through scaleX", &[seq[2].offset])?;
                }
            }
        }
        if let Some(press) = e.unique("crouch") {
            for (mid, _, _) in method_names(e, player, false)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let code = e.code(mid)?;
                for seq in windows(&code, &["getlocal_0", "getproperty", "callpropvoid"]) {
                    let Some(field) = e.member(&seq[1])? else {
                        continue;
                    };
                    if e.member(&seq[2])?.as_deref() == Some(&press)
                        && field_at(&fields, Some(&field)) == Some("Boolean")
                    {
                        e.emit("static_side", field, player, mid, "Player Boolean passed directly to the identified native crouch routine", &[seq[2].offset])?;
                    }
                }
            }
        }
        if root.is_some() {
            let name = e.unique("player_name");
            let singleton = e.unique("chat_instance");
            for (mid, _, _) in method_names(e, player, false)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let code = e.code(mid)?;
                for seq in windows(
                    &code,
                    &[
                        "getlocal_0",
                        "getproperty",
                        "iffalse",
                        "getlex",
                        "getproperty",
                    ],
                ) {
                    let target = e.member(&seq[3])?;
                    let Some(target) = unique_class(e, target.as_deref()) else {
                        continue;
                    };
                    if let Some(singleton) = singleton.as_deref()
                        && e.member(&seq[1])? == name
                        && e.member(&seq[4])?.as_deref() == Some(singleton)
                        && slot_names(e, target, target.name)?.contains(singleton)
                    {
                        e.emit(
                            "ui_scoreboard_class_name",
                            e.name(target.name)?,
                            player,
                            mid,
                            "name-guarded player display update reaches typed UI singleton",
                            &[seq[3].offset],
                        )?;
                    }
                }
            }
        }
    }
    if let Some(manager) = manager {
        for (mid, _, _) in all_methods(e, manager)? {
            if index.bodies.contains_key(&mid)
                && has_member(e, &e.code(mid)?, &["setproperty"], "rotation")?
            {
                e.emit(
                    "terrain_rotation",
                    "rotation",
                    manager,
                    mid,
                    "native map manager writes the unobfuscated display rotation property",
                    &[],
                )?;
            }
        }
    }
    let cheese = e.unique("cheese_packet_class_name");
    if let (Some(manager), Some(manager_name), Some(cheese)) = (
        manager,
        manager_name.as_deref(),
        unique_class(e, cheese.as_deref()),
    ) && index.bodies.contains_key(&cheese.constructor)
    {
        let code = e.code(cheese.constructor)?;
        for seq in windows(&code, &["getlex", "callproperty"]) {
            if e.member(&seq[0])?.as_deref() != Some(manager_name)
                || arg(&seq[1], seq[1].operands.len() - 1)? != 0
            {
                continue;
            }
            let member = e.member(&seq[1])?;
            for (mid, name, method) in method_names(e, manager, true)? {
                if member.as_deref() == Some(&name)
                    && method.params.is_empty()
                    && matches!(e.name(method.returns)?.as_str(), "Number" | "int")
                    && index.bodies.contains_key(&mid)
                    && has_member(e, &e.code(mid)?, &["callproperty"], "sqrt")?
                {
                    e.emit(
                        "cheese_verify",
                        name,
                        manager,
                        mid,
                        "cheese packet calls numeric map distance routine using native sqrt",
                        &[],
                    )?;
                }
            }
        }
    }
    for owner in &index.classes {
        for (mid, _, _) in all_methods(e, owner)? {
            if !index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            for seq in windows(
                &code,
                &[
                    "inclocal_i",
                    "getlocal_2",
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "iflt",
                    "getlex",
                ],
            ) {
                let frame = e.member(&seq[7])?;
                if let Some(frame) = unique_class(e, frame.as_deref())
                    && e.member(&seq[5])?.as_deref() == Some("length")
                    && arg(&seq[0], 0)? == 2
                    && seq[6]
                        .targets
                        .first()
                        .is_some_and(|target| *target < seq[6].offset as i64)
                {
                    e.emit("frame_loop_class_name", e.name(frame.name)?, owner, mid, "frame dispatcher reaches state owner after a backward iteration over the native update list", &[seq[7].offset])?;
                }
            }
        }
    }
    let frame_name = e.unique("frame_loop_class_name");
    if let (Some(frame), Some(frame_name)) = (
        unique_class(e, frame_name.as_deref()),
        frame_name.as_deref(),
    ) {
        let mut slots = BTreeSet::new();
        for entry in &frame.static_traits {
            let TraitData::Slot { type_name, .. } = entry.data else {
                continue;
            };
            if matches!(e.name(type_name)?.as_str(), "int" | "uint" | "Number") {
                slots.insert(e.name(entry.name)?);
            }
        }
        for owner in &index.classes {
            for (mid, _, _) in all_methods(e, owner)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let code = e.code(mid)?;
                for seq in windows(
                    &code,
                    &["iftrue", "pop", "getlocal", "getlex", "getproperty"],
                ) {
                    let Some(field) = e.member(&seq[4])? else {
                        continue;
                    };
                    if e.member(&seq[3])?.as_deref() == Some(frame_name) && slots.contains(&field) {
                        e.emit(
                            "victory_time",
                            field,
                            owner,
                            mid,
                            "numeric per-frame state read in native conditional victory expression",
                            &[seq[4].offset],
                        )?;
                    }
                }
            }
        }
    }
    for key in ["chat_class_name", "ui_element_class_name"] {
        let name = e.unique(key);
        let Some(owner) = unique_class(e, name.as_deref()) else {
            continue;
        };
        for (mid, _, _) in method_names(e, owner, false)? {
            if !index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            for seq in windows(
                &code,
                &[
                    "getlocal_0",
                    "getproperty",
                    "getproperty",
                    "setproperty",
                    "returnvoid",
                ],
            ) {
                let Some(field) = e.member(&seq[1])? else {
                    continue;
                };
                if e.member(&seq[2])?.as_deref() == Some("x")
                    && e.member(&seq[3])?.as_deref() == Some("x")
                    && inherits(
                        e,
                        field_type(e, owner, &field)?.as_deref(),
                        "flash.display::DisplayObject",
                    )?
                {
                    e.emit(
                        "chat_container",
                        field,
                        owner,
                        mid,
                        "native component copies this display container x into its own x",
                        &[seq[3].offset],
                    )?;
                }
            }
        }
    }
    Ok(())
}
