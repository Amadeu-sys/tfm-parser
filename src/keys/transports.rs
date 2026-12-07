//! Static transport and framing evidence from declared types and bytecode.

use std::collections::{BTreeMap, BTreeSet};

use super::casting::{field_at, has_member, slot_names};
use super::components::{inherits, unique_class};
use super::constants::Constants;
use super::families::{DefaultValue, defaults, local_register, method_names, windows};
use super::packet_types::protocol_header;
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg};
use crate::abc::Instance;
use crate::instructions::Instruction;

type Bridge = (String, String, String);

fn bridge_accesses(
    e: &Extractor<'_, '_>,
    cls: &Instance,
    code: &[Instruction],
) -> RuleResult<Vec<Bridge>> {
    let pattern = [
        "getlex",
        "getproperty",
        "dup",
        "setlocal",
        "getlocal_0",
        "getproperty",
        "getproperty",
        "getlocal",
        "getlocal_0",
        "getproperty",
        "call",
        "kill",
        "getlex",
        "astypelate",
    ];
    let fields = e.fields(cls)?;
    let mut bridges = Vec::new();
    for seq in windows(code, &pattern) {
        if e.member(&seq[12])?.as_deref() != Some("flash.net::Socket")
            || arg(&seq[10], 0)? != 1
            || local_register(&seq[3]) != local_register(&seq[7])
            || local_register(&seq[3]) != Some(arg(&seq[11], 0)?)
        {
            continue;
        }
        let (Some(key), Some(identifier)) = (e.member(&seq[5])?, e.member(&seq[9])?) else {
            continue;
        };
        if field_at(&fields, Some(&key)) != Some("String")
            || !matches!(field_at(&fields, Some(&identifier)), Some("int" | "uint"))
        {
            continue;
        }
        let dynamic = arg(&seq[6], 0)?;
        if !e
            .index
            .multinames
            .get(dynamic)
            .and_then(Option::as_ref)
            .is_some_and(|name| matches!(name.kind, 0x1b | 0x1c))
        {
            continue;
        }
        if let (Some(owner), Some(singleton)) = (e.member(&seq[0])?, e.member(&seq[1])?) {
            bridges.push((key, owner, singleton));
        }
    }
    Ok(bridges)
}

fn members(
    e: &Extractor<'_, '_>,
    code: &[Instruction],
    opcodes: &[&str],
) -> RuleResult<BTreeSet<String>> {
    let values = code
        .iter()
        .filter(|op| opcodes.contains(&op.name))
        .map(|op| e.member(op))
        .collect::<RuleResult<Vec<_>>>()?;
    Ok(values.into_iter().flatten().collect())
}

pub fn transports(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    for native in &index.classes {
        if e.name(native.parent)? != "flash.net::Socket"
            || !index.bodies.contains_key(&native.constructor)
        {
            continue;
        }
        let fields = e.fields(native)?;
        let ctor = &index.methods[native.constructor];
        if fields.len() != 1 {
            continue;
        }
        let Some((field, (_, kind))) = fields.first() else {
            continue;
        };
        if unique_class(e, kind.as_str()).is_none() {
            continue;
        }
        let code = e.code(native.constructor)?;
        if e.params(ctor)?.first() == Some(kind) {
            for seq in windows(&code, &["getlocal_0", "getlocal_1", "initproperty"]) {
                if e.member(&seq[2])?.as_deref() == Some(field) {
                    e.emit("socket_property", field.clone(), native, native.constructor, "sole Socket-subclass owner/state link initialized from its typed constructor argument", &[seq[2].offset])?;
                }
            }
        }
        for seq in windows(&code, &["constructprop", "initproperty"]) {
            if e.member(&seq[0])?.as_deref() == Some(kind)
                && e.member(&seq[1])?.as_deref() == Some(field)
            {
                e.emit("socket_property", field.clone(), native, native.constructor, "sole Socket-subclass state field initialized by constructing its declared type", &[seq[1].offset])?;
            }
        }
    }
    let mut receivers = Vec::new();
    for cls in &index.classes {
        for (mid, name, method) in method_names(e, cls, false)? {
            if e.params(method)? != ["flash.events::ProgressEvent", "Boolean"]
                || defaults(index, method)? != [DefaultValue::Null, DefaultValue::from(false)]
                || !index.bodies.contains_key(&mid)
            {
                continue;
            }
            let code = e.code(mid)?;
            let reads = members(e, &code, &["getproperty"])?;
            let fields = e.fields(cls)?;
            let mut sockets = BTreeSet::new();
            for (field, (_, kind)) in fields {
                if reads.contains(&field) && inherits(e, Some(&kind), "flash.net::Socket")? {
                    sockets.insert(field);
                }
            }
            if sockets.is_empty() {
                sockets.extend(
                    bridge_accesses(e, cls, &code)?
                        .into_iter()
                        .map(|(key, _, _)| key),
                );
            }
            if sockets.len() == 1 && reads.contains("bytesAvailable") {
                let Some(socket) = sockets.into_iter().next() else {
                    continue;
                };
                receivers.push((cls, mid, socket));
                e.emit("event_socket_data", name, cls, mid, "ProgressEvent/Boolean receiver reads bytesAvailable on typed or proven registry-bridged Socket", &[])?;
            }
        }
    }
    let [(cls, receive_mid, socket)] = receivers.as_slice() else {
        return Ok(());
    };
    let cls = *cls;
    let receive_mid = *receive_mid;
    let owner_name = e.name(cls.name)?;
    let fields = e.fields(cls)?;
    let code = e.code(receive_mid)?;
    let bridges: BTreeSet<_> = bridge_accesses(e, cls, &code)?.into_iter().collect();
    if bridges.is_empty() {
        e.emit(
            "socket2_class_name",
            owner_name.clone(),
            cls,
            receive_mid,
            "owner of direct typed Socket access used by framing receiver",
            &[],
        )?;
        e.emit(
            "socket_name",
            socket.clone(),
            cls,
            receive_mid,
            "declared native Socket field in direct transport",
            &[],
        )?;
    } else {
        for (_, owner, singleton) in bridges {
            e.emit(
                "socket2_class_name",
                owner,
                cls,
                receive_mid,
                "native registry bridge owner used to resolve Socket access",
                &[],
            )?;
            e.emit(
                "socket_name",
                singleton,
                cls,
                receive_mid,
                "static registry singleton used by proven Socket accessor",
                &[],
            )?;
        }
    }
    if let Some(native) = unique_class(e, field_at(&fields, Some(socket))) {
        for (field, (_, kind)) in e.fields(native)? {
            if kind == owner_name {
                e.emit(
                    "socket_property",
                    field,
                    native,
                    native.constructor,
                    "Socket subclass back-reference declared as framing/transport owner",
                    &[],
                )?;
            }
        }
    }
    for (i, op) in code
        .iter()
        .enumerate()
        .filter(|(_, op)| op.name == "getlex")
    {
        let member = e.member(op)?;
        let Some(dispatcher) = unique_class(e, member.as_deref()) else {
            continue;
        };
        for (mid, name, method) in method_names(e, dispatcher, true)? {
            if e.params(method)? != ["flash.utils::ByteArray"] || e.name(method.returns)? != "void"
            {
                continue;
            }
            for call in code[i + 1..(i + 16).min(code.len())]
                .iter()
                .filter(|call| call.name == "callpropvoid")
            {
                if e.member(call)?.as_deref() == Some(&name)
                    && arg(call, call.operands.len() - 1)? == 1
                {
                    e.emit(
                        "packet_handler_class_name",
                        e.name(dispatcher.name)?,
                        cls,
                        receive_mid,
                        "framing receiver calls this typed static ByteArray dispatcher",
                        &[op.offset],
                    )?;
                    e.emit(
                        "packet_handler",
                        name,
                        dispatcher,
                        mid,
                        "ByteArray entry point called by native progress/framing handler",
                        &[],
                    )?;
                    break;
                }
            }
        }
    }
    for seq in code.windows(8) {
        if !seq[..3]
            .iter()
            .map(|op| op.name)
            .eq(["multiply", "lshift", "bitor"])
            || !matches!(seq[3].name, "setproperty" | "initproperty")
            || seq[4].name != "getlocal_0"
            || seq[5].name != "dup"
            || !seq[6].name.starts_with("setlocal")
            || seq[7].name != "getproperty"
        {
            continue;
        }
        if let (Some(length), Some(offset)) = (e.member(&seq[3])?, e.member(&seq[7])?)
            && matches!(field_at(&fields, Some(&length)), Some("int" | "uint"))
            && matches!(field_at(&fields, Some(&offset)), Some("int" | "uint"))
        {
            e.emit(
                "data_len",
                length,
                cls,
                receive_mid,
                "framing length assembled by shifted bitwise accumulation",
                &[seq[3].offset],
            )?;
            e.emit(
                "data_offset",
                offset,
                cls,
                receive_mid,
                "integer byte offset advanced immediately after framing length update",
                &[seq[7].offset],
            )?;
        }
    }
    let writes = members(e, &code, &["setproperty", "initproperty"])?;
    let boolean_writes: Vec<_> = writes
        .into_iter()
        .filter(|field| field_at(&fields, Some(field)) == Some("Boolean"))
        .collect();
    if let [field] = boolean_writes.as_slice() {
        e.emit(
            "read_data",
            field.clone(),
            cls,
            receive_mid,
            "only Boolean framing state written by the native progress receiver",
            &[],
        )?;
    }
    let mut counters = BTreeSet::new();
    for seq in windows(&code, &["getproperty", "increment_i", "setproperty"]) {
        if let Some(field) = e.member(&seq[0])?
            && e.member(&seq[2])?.as_deref() == Some(&field)
            && matches!(field_at(&fields, Some(&field)), Some("int" | "uint"))
        {
            counters.insert(field);
        }
    }
    for seq in windows(
        &code,
        &[
            "getlocal_0",
            "dup",
            "setlocal",
            "getproperty",
            "increment_i",
            "setlocal",
            "getlocal",
            "getlocal",
            "setproperty",
        ],
    ) {
        if local_register(&seq[2]) != local_register(&seq[6])
            || local_register(&seq[5]) != local_register(&seq[7])
        {
            continue;
        }
        if let Some(field) = e.member(&seq[3])?
            && e.member(&seq[8])?.as_deref() == Some(&field)
            && matches!(field_at(&fields, Some(&field)), Some("int" | "uint"))
        {
            counters.insert(field);
        }
    }
    for field in [e.unique("data_len"), e.unique("data_offset")]
        .into_iter()
        .flatten()
    {
        counters.remove(&field);
    }
    for field in counters {
        e.emit(
            "data_id",
            field,
            cls,
            receive_mid,
            "remaining integer sequence counter incremented by framing receiver",
            &[],
        )?;
    }
    let mut senders = Vec::new();
    let packet = e.unique("packet_out_class_name");
    let self_slots = slot_names(e, cls, cls.name)?;
    for (mid, name, method) in method_names(e, cls, false)? {
        if !index.bodies.contains_key(&mid) {
            continue;
        }
        let operations = e.code(mid)?;
        let calls = members(e, &operations, &["callproperty", "callpropvoid"])?;
        if let Some(packet) = packet.as_deref()
            && e.params(method)? == [packet]
            && e.name(method.returns)? == "void"
            && self_slots.len() == 2
            && calls.contains("writeBytes")
            && calls.contains("flush")
            && (has_member(e, &operations, &["astype", "coerce"], "flash.net::Socket")?
                || !bridge_accesses(e, cls, &operations)?.is_empty())
        {
            senders.push((mid, name.clone()));
            e.emit("socket_class_name", owner_name.clone(), cls, mid, "two self-typed transports, typed packet sender, native Socket writeBytes and flush", &[])?;
            e.emit(
                "data_sender",
                name,
                cls,
                mid,
                "native typed packet sender writes bytes and flushes a Socket",
                &[],
            )?;
        }
        if method.flags & 4 != 0 {
            let reads = members(e, &operations, &["getproperty"])?;
            let arrays: Vec<_> = reads
                .into_iter()
                .filter(|field| field_at(&fields, Some(field)) == Some("Array"))
                .collect();
            if let [field] = arrays.as_slice() {
                e.emit(
                    "packet_keys_array",
                    field.clone(),
                    cls,
                    mid,
                    "sole declared Array read by rest-argument transport key setup",
                    &[],
                )?;
            }
        }
    }
    let mut login_found = false;
    if let [(_, sender)] = senders.as_slice() {
        let mut constants = Constants::new(index);
        let mut roles = BTreeMap::new();
        if let Some(packet) = packet.as_deref() {
            for candidate in &index.classes {
                if e.name(candidate.parent)? == packet
                    && protocol_header(e, candidate, &mut constants)? == Some((26, 8))
                {
                    roles.insert(e.name(candidate.name)?, "main_socket_instance");
                    login_found = true;
                }
            }
        }
        if let Some(cast) = e.unique("casting_packet_class_name") {
            roles.insert(cast, "bulle_socket_instance");
        }
        for owner in &index.classes {
            for (mid, _, _) in all_methods(e, owner)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let operations = e.code(mid)?;
                for i in 0..operations.len().saturating_sub(2) {
                    let (first, next) = (&operations[i], &operations[i + 1]);
                    if first.name != "getlex"
                        || e.member(first)?.as_deref() != Some(&owner_name)
                        || next.name != "getproperty"
                    {
                        continue;
                    }
                    let Some(instance) = e.member(next)? else {
                        continue;
                    };
                    if !self_slots.contains(&instance) {
                        continue;
                    }
                    for j in i + 2..(i + 256).min(operations.len()) {
                        let op = &operations[j];
                        if op.name == "constructprop"
                            && let Some(role) =
                                e.member(op)?.as_ref().and_then(|name| roles.get(name))
                        {
                            if has_member(
                                e,
                                &operations[j + 1..(j + 8).min(operations.len())],
                                &["callpropvoid"],
                                sender,
                            )? {
                                e.emit(role, instance.clone(), owner, mid, "transport instance sends protocol-identified login or casting packet", &[op.offset])?;
                            }
                            break;
                        }
                        if matches!(op.name, "returnvoid" | "returnvalue") {
                            break;
                        }
                    }
                }
                for (i, op) in operations
                    .iter()
                    .enumerate()
                    .filter(|(_, op)| op.name == "constructprop")
                {
                    let Some(member) = e.member(op)? else {
                        continue;
                    };
                    let Some(role) = roles.get(&member) else {
                        continue;
                    };
                    let mut j = i + 1;
                    j += usize::from(operations.get(j).is_some_and(|next| next.name == "coerce"));
                    let Some(seq) = operations.get(j..j + 5) else {
                        continue;
                    };
                    if !seq[0].name.starts_with("setlocal")
                        || seq[1].name != "getlex"
                        || seq[2].name != "getproperty"
                        || !seq[3].name.starts_with("getlocal")
                        || seq[4].name != "callpropvoid"
                    {
                        continue;
                    }
                    if let Some(instance) = e.member(&seq[2])?
                        && e.member(&seq[1])?.as_deref() == Some(&owner_name)
                        && self_slots.contains(&instance)
                        && local_register(&seq[0]) == local_register(&seq[3])
                        && e.member(&seq[4])?.as_deref() == Some(sender)
                    {
                        e.emit(role, instance, owner, mid, "constructed protocol packet stored in the exact local passed to this transport", &[op.offset])?;
                    }
                }
            }
        }
    }
    let callbacks = method_names(e, cls, false)?;
    for (mid, _, _) in all_methods(e, cls)? {
        if !index.bodies.contains_key(&mid) {
            continue;
        }
        let code = e.code(mid)?;
        for seq in windows(
            &code,
            &[
                "getlex",
                "getproperty",
                "getlocal_0",
                "getproperty",
                "callpropvoid",
            ],
        ) {
            if e.member(&seq[0])?.as_deref() != Some("flash.events::Event")
                || e.member(&seq[1])?.as_deref() != Some("CLOSE")
                || e.member(&seq[4])?.as_deref() != Some("addEventListener")
            {
                continue;
            }
            let Some(callback) = e.member(&seq[3])? else {
                continue;
            };
            for (_, name, method) in &callbacks {
                if name == &callback && e.params(method)? == ["flash.events::Event"] {
                    e.emit(
                        "event_bulle_socket_close",
                        callback.clone(),
                        cls,
                        mid,
                        "typed Event callback bound to native transport CLOSE event",
                        &[seq[4].offset],
                    )?;
                    break;
                }
            }
        }
    }
    if let ([(mid, _)], Some(room)) = (senders.as_slice(), e.unique("bulle_socket_instance"))
        && login_found
        && self_slots.len() == 2
        && self_slots.contains(&room)
        && let Some(other) = self_slots.iter().find(|slot| *slot != &room)
    {
        e.emit("main_socket_instance", other.clone(), cls, *mid, "remaining member of the proven main/room transport pair; room identified by casting traffic and login protocol class present", &[])?;
    }
    Ok(())
}
