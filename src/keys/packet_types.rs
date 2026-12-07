//! Identify packet types from their constant superclass constructor headers.

use super::constants::{Constant, Constants};
use super::{Extractor, RuleResult, arg};
use crate::abc::Instance;

pub(super) fn protocol_header(
    e: &Extractor<'_, '_>,
    cls: &Instance,
    constants: &mut Constants<'_, '_>,
) -> RuleResult<Option<(u8, u8)>> {
    if !e.index.bodies.contains_key(&cls.constructor) {
        return Ok(None);
    }
    let code = e.code(cls.constructor)?;
    let mut calls = code
        .iter()
        .enumerate()
        .filter(|(_, op)| op.name == "constructsuper");
    let Some((i, op)) = calls.next() else {
        return Ok(None);
    };
    if calls.next().is_some() || arg(op, 0)? != 2 {
        return Ok(None);
    }
    let Some(values) = constants.stack_expression(cls, &code[..i]) else {
        return Ok(None);
    };
    let [Constant::Class(owner), a, b] = values.as_slice() else {
        return Ok(None);
    };
    if *owner != e.name(cls.name)? {
        return Ok(None);
    }
    Ok(header_byte(a).zip(header_byte(b)))
}

fn header_byte(value: &Constant) -> Option<u8> {
    if !matches!(value, Constant::Int(_) | Constant::Float(_)) {
        return None;
    }
    let number = u8::try_from(value.as_i64()?).ok()?;
    value.equals_i64(i64::from(number)).then_some(number)
}

pub fn packet_types(e: &mut Extractor<'_, '_>) -> RuleResult {
    let Some(base) = e.unique("packet_out_class_name") else {
        return Ok(());
    };
    let index = e.index;
    let mut constants = Constants::new(index);
    for cls in &index.classes {
        if e.name(cls.parent)? != base {
            continue;
        }
        let Some(header) = protocol_header(e, cls, &mut constants)? else {
            continue;
        };
        let key = match header {
            (5, 19) => "cheese_packet_class_name",
            (5, 18) => "hole_packet_class_name",
            (5, 20) => "casting_packet_class_name",
            (6, 26) => "command_packet_class_name",
            (4, 9) => "crouch_packet_class_name",
            _ => continue,
        };
        e.emit(
            key,
            e.name(cls.name)?,
            cls,
            cls.constructor,
            &format!("typed packet superclass receives proven protocol header {header:?}"),
            &[],
        )?;
    }
    Ok(())
}
