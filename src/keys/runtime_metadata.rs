//! Passive loader metadata and typed clock setup descriptors.

use super::casting::{controller_fields, field_at, has_member};
use super::components::unique_class;
use super::families::windows;
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg};

pub fn runtime_metadata(e: &mut Extractor<'_, '_>) -> RuleResult {
    let index = e.index;
    let mut clocks = Vec::new();
    for cls in &index.classes {
        let fields = controller_fields(e, cls)?;
        for (mid, _, _) in all_methods(e, cls)? {
            if !index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            for pair in code.windows(2) {
                let (op, write) = (&pair[0], &pair[1]);
                if !matches!(write.name, "setproperty" | "initproperty") {
                    continue;
                }
                let Some(field) = e.member(write)? else {
                    continue;
                };
                if op.name == "getproperty"
                    && e.member(op)?.as_deref() == Some("loaderURL")
                    && field_at(&fields, Some(&field)) == Some("String")
                {
                    e.emit(
                        "loader_url",
                        field,
                        cls,
                        mid,
                        "String field stores native LoaderInfo.loaderURL",
                        &[write.offset],
                    )?;
                }
            }
            for seq in windows(
                &code,
                &[
                    "getlocal_0",
                    "getlex",
                    "getproperty",
                    "getproperty",
                    "getproperty",
                    "initproperty",
                ],
            ) {
                let Some(field) = e.member(&seq[5])? else {
                    continue;
                };
                if e.member(&seq[1])?.as_deref() == Some("stage")
                    && e.member(&seq[2])?.as_deref() == Some("loaderInfo")
                    && e.member(&seq[3])?.as_deref() == Some("bytes")
                    && e.member(&seq[4])?.as_deref() == Some("length")
                    && matches!(
                        field_at(&fields, Some(&field)),
                        Some("int" | "uint" | "Number")
                    )
                {
                    e.emit("bypass_code", field, cls, mid, "legacy key denotes stored Stage.loaderInfo.bytes.length, not executable bypass code", &[seq[5].offset])?;
                }
            }
            if !has_member(e, &code, &["findpropstrict", "constructprop"], "Date")? {
                continue;
            }
            let mut timers = Vec::new();
            let mut timestamps = Vec::new();
            for (i, pair) in code.windows(2).enumerate() {
                let (op, next) = (&pair[0], &pair[1]);
                if op.name == "getproperty"
                    && next.name == "callpropvoid"
                    && e.member(next)?.as_deref() == Some("start")
                    && arg(next, next.operands.len() - 1)? == 0
                    && let Some(timer) = e.member(op)?
                    && field_at(&fields, Some(&timer)) == Some("flash.utils::Timer")
                    && has_member(
                        e,
                        &code[(i + 2)..(i + 9).min(code.len())],
                        &["constructprop"],
                        "Date",
                    )?
                {
                    timers.push((timer, next.offset));
                }
                if op.name == "subtract"
                    && matches!(next.name, "initproperty" | "setproperty")
                    && let Some(field) = e.member(next)?
                    && matches!(
                        field_at(&fields, Some(&field)),
                        Some("int" | "uint" | "Number")
                    )
                {
                    timestamps.push((field, next.offset));
                }
            }
            if let ([(timer, toffset)], [(timestamp, offset)]) =
                (timers.as_slice(), timestamps.as_slice())
            {
                clocks.push((
                    cls,
                    mid,
                    (timer.clone(), *toffset),
                    (timestamp.clone(), *offset),
                ));
            }
        }
    }
    if let [(cls, mid, (timer, toffset), (timestamp, offset))] = clocks.as_slice() {
        for (key, value, pos) in [
            ("check_timer", timer, toffset),
            ("check_timestamp", timestamp, offset),
        ] {
            e.emit(
                key,
                value.clone(),
                cls,
                *mid,
                "native typed clock setup descriptor",
                &[*pos],
            )?;
        }
    }
    let owner_name = e.unique("timer_class_name");
    if let Some(owner) = unique_class(e, owner_name.as_deref()) {
        let fields = controller_fields(e, owner)?;
        for cls in &index.classes {
            for (mid, _, _) in all_methods(e, cls)? {
                if !index.bodies.contains_key(&mid) {
                    continue;
                }
                let code = e.code(mid)?;
                for seq in windows(
                    &code,
                    &["getlex", "getproperty", "iffalse", "findpropstrict"],
                ) {
                    let Some(field) = e.member(&seq[1])? else {
                        continue;
                    };
                    if e.member(&seq[0])? == owner_name
                        && e.member(&seq[3])?.as_deref() == Some("Error")
                        && field_at(&fields, Some(&field)) == Some("Boolean")
                    {
                        e.emit(
                            "timer_instance",
                            field,
                            cls,
                            mid,
                            "Boolean timer initialization guard checked before constructing Error",
                            &[seq[1].offset],
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}
