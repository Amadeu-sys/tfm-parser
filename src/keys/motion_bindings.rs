//! Identify movement routines from typed state reads, writes and signatures.

use std::collections::BTreeSet;

use super::casting::{field_at, has_member, slot_names};
use super::components::unique_class;
use super::families::{method_names, windows};
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg};
use crate::instructions::Instruction;

type Names = BTreeSet<String>;

fn members(e: &Extractor<'_, '_>, code: &[Instruction], opcodes: &[&str]) -> RuleResult<Names> {
    let names = code
        .iter()
        .filter(|op| opcodes.contains(&op.name))
        .map(|op| e.member(op))
        .collect::<RuleResult<Vec<_>>>()?;
    Ok(names.into_iter().flatten().collect())
}

const WRITES: &[&str] = &["setproperty", "initproperty"];

pub fn motion_bindings(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let player_name = e.unique("player_class_name");
    let vector_name = e.unique("b2vec2");
    let (Some(player), Some(vector)) = (
        unique_class(e, player_name.as_deref()),
        unique_class(e, vector_name.as_deref()),
    ) else {
        return Ok(());
    };
    let player_name = e.name(player.name)?;
    let fields = e.fields(player)?;
    let vector_fields = e.fields(vector)?;
    let physical = e.unique("player_physics");
    let x = e.unique("pos_x");
    let y = e.unique("pos_y");
    let left = e.unique("player_moving_left");
    let right = e.unique("player_moving_right");
    let directions: Names = [left.clone(), right.clone()]
        .into_iter()
        .flatten()
        .collect();
    let valid_directions = left.is_some() && right.is_some();
    let bitmap = e.unique("player_bitmap");
    let methods = method_names(e, player, false)?;
    let mut mirrors = Names::new();
    if bitmap.is_some() {
        for (mid, name, method) in &methods {
            if e.params(method)? != ["Boolean"] || !index.bodies.contains_key(mid) {
                continue;
            }
            let code = e.code(*mid)?;
            if has_member(e, &code, WRITES, "scaleX")?
                && has_member(e, &code, &["getproperty"], "scaleX")?
            {
                mirrors.insert(name.clone());
            }
        }
    }
    for (mid, name, method) in &methods {
        let mid = *mid;
        if e.params(method)? != ["Boolean", "Boolean"] || !index.bodies.contains_key(&mid) {
            continue;
        }
        let code = e.code(mid)?;
        let written = members(e, &code, WRITES)?;
        let bools: Names = written
            .into_iter()
            .filter(|field| field_at(&fields, Some(field)) == Some("Boolean"))
            .collect();
        if let Some(bitmap) = bitmap.as_deref()
            && bools.len() == 2
            && has_member(e, &code, &["getproperty"], bitmap)?
            && !members(e, &code, &["callpropvoid"])?.is_disjoint(&mirrors)
        {
            e.emit("static_animation", name.clone(), player, mid, "two-Boolean animation entry clears two motion flags and invokes the verified avatar mirror routine", &[])?;
            for seq in windows(
                &code,
                &[
                    "getlocal_2",
                    "iffalse",
                    "getlocal_0",
                    "getproperty",
                    "convert_b",
                    "setlocal_1",
                ],
            ) {
                let Some(field) = e.member(&seq[3])? else {
                    continue;
                };
                if field_at(&fields, Some(&field)) == Some("Boolean") {
                    e.emit("static_side", field, player, mid, "animation second argument selects stored Boolean facing as first-argument fallback", &[seq[3].offset])?;
                }
            }
        }
        let mut assigned = indexmap::IndexMap::new();
        for local in ["getlocal_1", "getlocal_2"] {
            for seq in windows(&code, &["getlocal_0", local, "initproperty"]) {
                if let Some(field) = e.member(&seq[2])? {
                    assigned.insert(field, local);
                }
            }
        }
        if let Some(frame) = e.unique("current_frame")
            && has_member(e, &code, WRITES, &frame)?
        {
            let boolean_args: Vec<_> = assigned
                .iter()
                .filter(|(field, _)| field_at(&fields, Some(field)) == Some("Boolean"))
                .collect();
            if boolean_args.len() == 2 && boolean_args[0].1 != boolean_args[1].1 {
                e.emit(
                    "static_animation",
                    name.clone(),
                    player,
                    mid,
                    "two-Boolean state/side animation routine updates the known animation frame",
                    &[],
                )?;
                for (field, local) in boolean_args {
                    let (key, role) = if *local == "getlocal_1" {
                        ("is_static", "state")
                    } else {
                        ("static_side", "side")
                    };
                    e.emit(
                        key,
                        field.clone(),
                        player,
                        mid,
                        &format!("native animation {role} argument assignment"),
                        &[],
                    )?;
                }
            }
            continue;
        }
        let left_arg = left.as_ref().and_then(|field| assigned.get(field)).copied();
        let right_arg = right
            .as_ref()
            .and_then(|field| assigned.get(field))
            .copied();
        if !matches!(
            (left_arg, right_arg),
            (Some("getlocal_1"), Some("getlocal_2")) | (Some("getlocal_2"), Some("getlocal_1"))
        ) {
            continue;
        }
        e.emit(
            "static_animation",
            name.clone(),
            player,
            mid,
            "native two-Boolean animation routine stores right and left movement arguments",
            &[],
        )?;
        let mut other = bools.difference(&directions);
        if let Some(field) = other.next()
            && other.next().is_none()
        {
            e.emit(
                "is_static",
                field.clone(),
                player,
                mid,
                "remaining Boolean movement/idle state updated alongside both direction flags",
                &[],
            )?;
        }
    }
    let body = e.unique("physics_body_class_name");
    if let Some(body) = unique_class(e, body.as_deref()) {
        let methods = method_names(e, body, false)?;
        let apply = [e.unique("body_apply_force"), e.unique("body_apply_impulse")];
        let mut wakes = Vec::new();
        for (mid, name, _) in &methods {
            if !apply.iter().flatten().any(|key| key == name) || !index.bodies.contains_key(mid) {
                continue;
            }
            let code = e.code(*mid)?;
            for seq in windows(
                &code[..code.len().min(12)],
                &[
                    "getlocal_0",
                    "callproperty",
                    "iffalse",
                    "getlocal_0",
                    "callpropvoid",
                ],
            ) {
                if arg(&seq[1], seq[1].operands.len() - 1)? == 0
                    && arg(&seq[4], seq[4].operands.len() - 1)? == 0
                {
                    wakes.push(e.member(&seq[4])?);
                }
            }
        }
        if let [Some(a), Some(b)] = wakes.as_slice()
            && a == b
        {
            for (mid, name, method) in methods {
                if &name != a
                    || !method.params.is_empty()
                    || e.name(method.returns)? != "void"
                    || !index.bodies.contains_key(&mid)
                {
                    continue;
                }
                let code = e.code(mid)?;
                if ["bitnot", "bitand"]
                    .into_iter()
                    .all(|name| code.iter().any(|op| op.name == name))
                {
                    for key in ["function_static", "function_static2"] {
                        e.emit(
                            key,
                            name.clone(),
                            body,
                            mid,
                            "both force and impulse wake body through this flag-clearing routine",
                            &[],
                        )?;
                    }
                }
            }
        }
    }
    let mut managers = Vec::new();
    for cls in &index.classes {
        let mut candidates = Vec::new();
        for (mid, name, method) in method_names(e, cls, true)? {
            if e.params(method)? != [player_name.as_str(), "Number"]
                || !index.bodies.contains_key(&mid)
            {
                continue;
            }
            let code = e.code(mid)?;
            let reads = members(e, &code, &["getproperty"])?;
            let writes = members(e, &code, WRITES)?;
            if physical.as_ref().is_some_and(|field| reads.contains(field))
                && x.as_ref().is_some_and(|field| writes.contains(field))
                && valid_directions
                && directions.is_subset(&reads)
                && code.iter().any(|op| op.name == "multiply")
            {
                let other: Names = writes
                    .into_iter()
                    .filter(|field| {
                        !fields.contains_key(field) && !vector_fields.contains_key(field)
                    })
                    .collect();
                candidates.push((mid, name, other, reads));
            }
        }
        if candidates.len() == 2 && candidates.iter().filter(|row| !row.2.is_empty()).count() == 1 {
            let mid = candidates[0].0;
            managers.push((cls, candidates));
            let name = e.name(cls.name)?;
            e.emit(
                "shaman_handler_class_name",
                name.clone(),
                cls,
                mid,
                "owner of paired typed horizontal updates with command-record and direct variants",
                &[],
            )?;
            e.emit(
                "anim_class_name",
                name,
                cls,
                mid,
                "native player motion/animation update manager",
                &[],
            )?;
        }
    }
    if let [(cls, candidates)] = managers.as_slice() {
        for (mid, name, other, reads) in candidates {
            let (keys, kind): (&[&str], _) = if other.is_empty() {
                (
                    &[
                        "change_player_speed2",
                        "horizontal_move_direct",
                        "update_coord",
                        "update_coord1",
                    ],
                    "direct velocity",
                )
            } else {
                (
                    &[
                        "change_player_speed1",
                        "horizontal_move_command",
                        "update_coord2",
                    ],
                    "command-record",
                )
            };
            for key in keys {
                e.emit(
                    key,
                    name.clone(),
                    cls,
                    *mid,
                    &format!("horizontal {kind} update with both direction flags"),
                    &[],
                )?;
            }
            if !other.is_empty() {
                for (field, (_, kind)) in &fields {
                    if let Some(state) = unique_class(e, kind.as_str())
                        && reads.contains(field)
                    {
                        let state_fields = e.fields(state)?;
                        if other.iter().all(|name| state_fields.contains_key(name)) {
                            e.emit("physics_state", field.clone(), cls, *mid, "typed Player command record owns the extra fields written by motion-command update", &[])?;
                        }
                    }
                }
            }
        }
    }
    let root = e.unique("game_root_class_name");
    if let (Some(root), Some(physical)) = (unique_class(e, root.as_deref()), physical.as_deref()) {
        let root_fields = e.fields(root)?;
        for (mid, name, method) in method_names(e, root, false)? {
            if e.params(method)? != ["flash.events::Event", "Boolean", "int"]
                || !index.bodies.contains_key(&mid)
            {
                continue;
            }
            let code = e.code(mid)?;
            if !has_member(e, &code, &["getproperty"], physical)? {
                continue;
            }
            e.emit(
                "movement_submit",
                name,
                root,
                mid,
                "native root Event/Boolean/int publisher reads local player physics",
                &[],
            )?;
            let mut caches = Names::new();
            for (component, key) in [("x", "movement_last_x"), ("y", "movement_last_y")] {
                for seq in code.windows(2) {
                    if seq[0].name != "getproperty"
                        || e.member(&seq[0])?.as_deref() != Some(component)
                        || !WRITES.contains(&seq[1].name)
                    {
                        continue;
                    }
                    let Some(field) = e.member(&seq[1])? else {
                        continue;
                    };
                    if matches!(
                        field_at(&root_fields, Some(&field)),
                        Some("Number" | "int" | "uint")
                    ) {
                        caches.insert(field.clone());
                        e.emit(
                            key,
                            field,
                            root,
                            mid,
                            &format!("movement publisher caches native display {component}"),
                            &[seq[1].offset],
                        )?;
                    }
                }
            }
            let written = members(e, &code, WRITES)?;
            let remaining: Vec<_> = written
                .difference(&caches)
                .filter(|field| {
                    matches!(
                        field_at(&root_fields, Some(field)),
                        Some("Number" | "int" | "uint")
                    )
                })
                .collect();
            if let [field] = remaining.as_slice() {
                e.emit(
                    "movement_last_tick",
                    (*field).clone(),
                    root,
                    mid,
                    "sole remaining numeric root cache written beside movement x/y",
                    &[],
                )?;
            }
        }
    }
    let mut releases = Vec::new();
    let mut boolean_methods = Vec::new();
    for (mid, name, method) in &methods {
        if e.params(method)? != ["Boolean"] || !index.bodies.contains_key(mid) {
            continue;
        }
        let code = e.code(*mid)?;
        let reads = members(e, &code, &["getproperty"])?;
        let writes = members(e, &code, WRITES)?;
        let calls: Names = members(e, &code, &["callproperty", "callpropvoid"])?
            .into_iter()
            .filter(|name| !name.is_empty())
            .map(|name| name.rsplit("::").next().unwrap_or("").to_owned())
            .collect();
        if calls.contains("getTimer")
            && calls.contains("random")
            && x.as_ref().is_some_and(|field| writes.contains(field))
            && y.as_ref().is_some_and(|field| writes.contains(field))
            && physical.as_ref().is_some_and(|field| reads.contains(field))
        {
            releases.push((*mid, name.clone(), reads.clone()));
            e.emit("crouch2", name.clone(), player, *mid, "Boolean release routine uses timer/random, player body and both velocity components", &[])?;
        }
        boolean_methods.push((*mid, name.clone(), writes, calls));
    }
    if let [(mid, release, release_reads)] = releases.as_slice() {
        let release_code = e.code(*mid)?;
        if let [_, _, null, cast, ..] = release_code.as_ref()
            && null.name == "pushnull"
            && cast.name == "coerce"
            && let Some(motion_type) = e.member(cast)?
        {
            for (id, name, writes, calls) in boolean_methods {
                if &name == release
                    || calls.contains("random")
                    || !writes.intersection(release_reads).any(|field| {
                        matches!(
                            field_at(&fields, Some(field)),
                            Some("int" | "uint" | "Number")
                        )
                    })
                {
                    continue;
                }
                let code = e.code(id)?;
                if let [_, _, null, cast, ..] = code.as_ref()
                    && null.name == "pushnull"
                    && cast.name == "coerce"
                    && e.member(cast)?.as_deref() == Some(&motion_type)
                {
                    e.emit("crouch", name, player, id, "timed Boolean press writes state consumed by the identified release routine", &[])?;
                }
            }
        }
    }
    if let (Some(press), Some(release)) = (e.unique("crouch"), e.unique("crouch2")) {
        for owner in &index.classes {
            if std::ptr::eq(owner, player) {
                continue;
            }
            for (mid, _, method) in all_methods(e, owner)? {
                if !index.bodies.contains_key(&mid)
                    || e.params(method)?
                        .iter()
                        .any(|param| param == "flash.utils::ByteArray")
                {
                    continue;
                }
                let code = e.code(mid)?;
                let calls = members(e, &code, &["callproperty", "callpropvoid"])?;
                let writes = members(e, &code, WRITES)?;
                if (calls.contains(&press) || calls.contains(&release))
                    && valid_directions
                    && directions.is_subset(&writes)
                {
                    for field in writes.difference(&directions) {
                        if field_at(&fields, Some(field)) == Some("Boolean") {
                            e.emit("is_down", field.clone(), owner, mid, "Boolean input latch written beside both direction flags by native crouch caller", &[])?;
                        }
                    }
                }
            }
        }
    }
    for owner in &index.classes {
        for (mid, _, method) in all_methods(e, owner)? {
            if !index.bodies.contains_key(&mid) {
                continue;
            }
            if !std::ptr::eq(owner, player) && e.params(method)?.first() != Some(&player_name) {
                continue;
            }
            let code = e.code(mid)?;
            for seq in windows(
                &code,
                &["negate", "getlex", "getproperty", "getproperty", "multiply"],
            ) {
                let class = e.member(&seq[1])?;
                let Some(cls) = unique_class(e, class.as_deref()) else {
                    continue;
                };
                let (Some(singleton), Some(height)) = (e.member(&seq[2])?, e.member(&seq[3])?)
                else {
                    continue;
                };
                if !matches!(
                    field_at(&e.fields(cls)?, Some(&height)),
                    Some("Number" | "int")
                ) || !slot_names(e, cls, cls.name)?.contains(&singleton)
                {
                    continue;
                }
                for (key, value) in [
                    ("mouse_info_class_name", e.name(cls.name)?),
                    ("mouse_info_instance", singleton),
                    ("jump_height", height),
                ] {
                    e.emit(key, value, owner, mid, "self-typed player configuration supplies multiplier of negated jump impulse", &[seq[4].offset])?;
                }
            }
        }
    }
    Ok(())
}
