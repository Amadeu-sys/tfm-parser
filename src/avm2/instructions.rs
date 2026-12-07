use crate::abc::Reader;
use serde::Serialize;

#[derive(Clone, Copy)]
enum OperandEncoding {
    Branch,
    Byte,
    SignedByte,
    Short,
    Switch,
    U30(&'static str),
}

fn schema(opcode: u8) -> Option<(&'static str, &'static [OperandEncoding])> {
    use OperandEncoding::*;

    Some(match opcode {
        0x01 => ("bkpt", &[]),
        0x02 => ("nop", &[]),
        0x03 => ("throw", &[]),
        0x04 => ("getsuper", &[U30("multiname")]),
        0x05 => ("setsuper", &[U30("multiname")]),
        0x06 => ("dxns", &[U30("string")]),
        0x07 => ("dxnslate", &[]),
        0x08 => ("kill", &[U30("local")]),
        0x09 => ("label", &[]),
        0x0c => ("ifnlt", &[Branch]),
        0x0d => ("ifnle", &[Branch]),
        0x0e => ("ifngt", &[Branch]),
        0x0f => ("ifnge", &[Branch]),
        0x10 => ("jump", &[Branch]),
        0x11 => ("iftrue", &[Branch]),
        0x12 => ("iffalse", &[Branch]),
        0x13 => ("ifeq", &[Branch]),
        0x14 => ("ifne", &[Branch]),
        0x15 => ("iflt", &[Branch]),
        0x16 => ("ifle", &[Branch]),
        0x17 => ("ifgt", &[Branch]),
        0x18 => ("ifge", &[Branch]),
        0x19 => ("ifstricteq", &[Branch]),
        0x1a => ("ifstrictne", &[Branch]),
        0x1b => ("lookupswitch", &[Switch]),
        0x1c => ("pushwith", &[]),
        0x1d => ("popscope", &[]),
        0x1e => ("nextname", &[]),
        0x1f => ("hasnext", &[]),
        0x20 => ("pushnull", &[]),
        0x21 => ("pushundefined", &[]),
        0x23 => ("nextvalue", &[]),
        0x24 => ("pushbyte", &[SignedByte]),
        0x25 => ("pushshort", &[Short]),
        0x26 => ("pushtrue", &[]),
        0x27 => ("pushfalse", &[]),
        0x28 => ("pushnan", &[]),
        0x29 => ("pop", &[]),
        0x2a => ("dup", &[]),
        0x2b => ("swap", &[]),
        0x2c => ("pushstring", &[U30("string")]),
        0x2d => ("pushint", &[U30("int")]),
        0x2e => ("pushuint", &[U30("uint")]),
        0x2f => ("pushdouble", &[U30("double")]),
        0x30 => ("pushscope", &[]),
        0x31 => ("pushnamespace", &[U30("namespace")]),
        0x32 => ("hasnext2", &[U30("local"), U30("local")]),
        0x35 => ("li8", &[]),
        0x36 => ("li16", &[]),
        0x37 => ("li32", &[]),
        0x38 => ("lf32", &[]),
        0x39 => ("lf64", &[]),
        0x3a => ("si8", &[]),
        0x3b => ("si16", &[]),
        0x3c => ("si32", &[]),
        0x3d => ("sf32", &[]),
        0x3e => ("sf64", &[]),
        0x40 => ("newfunction", &[U30("method")]),
        0x41 => ("call", &[U30("count")]),
        0x42 => ("construct", &[U30("count")]),
        0x43 => ("callmethod", &[U30("dispatch"), U30("count")]),
        0x44 => ("callstatic", &[U30("method"), U30("count")]),
        0x45 => ("callsuper", &[U30("multiname"), U30("count")]),
        0x46 => ("callproperty", &[U30("multiname"), U30("count")]),
        0x47 => ("returnvoid", &[]),
        0x48 => ("returnvalue", &[]),
        0x49 => ("constructsuper", &[U30("count")]),
        0x4a => ("constructprop", &[U30("multiname"), U30("count")]),
        0x4c => ("callproplex", &[U30("multiname"), U30("count")]),
        0x4e => ("callsupervoid", &[U30("multiname"), U30("count")]),
        0x4f => ("callpropvoid", &[U30("multiname"), U30("count")]),
        0x50 => ("sxi1", &[]),
        0x51 => ("sxi8", &[]),
        0x52 => ("sxi16", &[]),
        0x53 => ("applytype", &[U30("count")]),
        0x55 => ("newobject", &[U30("count")]),
        0x56 => ("newarray", &[U30("count")]),
        0x57 => ("newactivation", &[]),
        0x58 => ("newclass", &[U30("class")]),
        0x59 => ("getdescendants", &[U30("multiname")]),
        0x5a => ("newcatch", &[U30("exception")]),
        0x5d => ("findpropstrict", &[U30("multiname")]),
        0x5e => ("findproperty", &[U30("multiname")]),
        0x5f => ("finddef", &[U30("multiname")]),
        0x60 => ("getlex", &[U30("multiname")]),
        0x61 => ("setproperty", &[U30("multiname")]),
        0x62 => ("getlocal", &[U30("local")]),
        0x63 => ("setlocal", &[U30("local")]),
        0x64 => ("getglobalscope", &[]),
        0x65 => ("getscopeobject", &[Byte]),
        0x66 => ("getproperty", &[U30("multiname")]),
        0x67 => ("getouterscope", &[U30("count")]),
        0x68 => ("initproperty", &[U30("multiname")]),
        0x6a => ("deleteproperty", &[U30("multiname")]),
        0x6c => ("getslot", &[U30("slot")]),
        0x6d => ("setslot", &[U30("slot")]),
        0x6e => ("getglobalslot", &[U30("slot")]),
        0x6f => ("setglobalslot", &[U30("slot")]),
        0x70 => ("convert_s", &[]),
        0x71 => ("esc_xelem", &[]),
        0x72 => ("esc_xattr", &[]),
        0x73 => ("convert_i", &[]),
        0x74 => ("convert_u", &[]),
        0x75 => ("convert_d", &[]),
        0x76 => ("convert_b", &[]),
        0x77 => ("convert_o", &[]),
        0x78 => ("checkfilter", &[]),
        0x80 => ("coerce", &[U30("multiname")]),
        0x81 => ("coerce_b", &[]),
        0x82 => ("coerce_a", &[]),
        0x83 => ("coerce_i", &[]),
        0x84 => ("coerce_d", &[]),
        0x85 => ("coerce_s", &[]),
        0x86 => ("astype", &[U30("multiname")]),
        0x87 => ("astypelate", &[]),
        0x88 => ("coerce_u", &[]),
        0x89 => ("coerce_o", &[]),
        0x90 => ("negate", &[]),
        0x91 => ("increment", &[]),
        0x92 => ("inclocal", &[U30("local")]),
        0x93 => ("decrement", &[]),
        0x94 => ("declocal", &[U30("local")]),
        0x95 => ("typeof", &[]),
        0x96 => ("not", &[]),
        0x97 => ("bitnot", &[]),
        0xa0 => ("add", &[]),
        0xa1 => ("subtract", &[]),
        0xa2 => ("multiply", &[]),
        0xa3 => ("divide", &[]),
        0xa4 => ("modulo", &[]),
        0xa5 => ("lshift", &[]),
        0xa6 => ("rshift", &[]),
        0xa7 => ("urshift", &[]),
        0xa8 => ("bitand", &[]),
        0xa9 => ("bitor", &[]),
        0xaa => ("bitxor", &[]),
        0xab => ("equals", &[]),
        0xac => ("strictequals", &[]),
        0xad => ("lessthan", &[]),
        0xae => ("lessequals", &[]),
        0xaf => ("greaterthan", &[]),
        0xb0 => ("greaterequals", &[]),
        0xb1 => ("instanceof", &[]),
        0xb2 => ("istype", &[U30("multiname")]),
        0xb3 => ("istypelate", &[]),
        0xb4 => ("in", &[]),
        0xc0 => ("increment_i", &[]),
        0xc1 => ("decrement_i", &[]),
        0xc2 => ("inclocal_i", &[U30("local")]),
        0xc3 => ("declocal_i", &[U30("local")]),
        0xc4 => ("negate_i", &[]),
        0xc5 => ("add_i", &[]),
        0xc6 => ("subtract_i", &[]),
        0xc7 => ("multiply_i", &[]),
        0xd0 => ("getlocal_0", &[]),
        0xd1 => ("getlocal_1", &[]),
        0xd2 => ("getlocal_2", &[]),
        0xd3 => ("getlocal_3", &[]),
        0xd4 => ("setlocal_0", &[]),
        0xd5 => ("setlocal_1", &[]),
        0xd6 => ("setlocal_2", &[]),
        0xd7 => ("setlocal_3", &[]),
        0xef => ("debug", &[Byte, U30("string"), Byte, U30("count")]),
        0xf0 => ("debugline", &[U30("count")]),
        0xf1 => ("debugfile", &[U30("string")]),
        0xf2 => ("bkptline", &[U30("count")]),
        0xf3 => ("timestamp", &[]),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum OperandValue {
    Integer(i64),
    Cases(Vec<i32>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operand {
    pub kind: &'static str,
    pub value: OperandValue,
}

impl Operand {
    fn integer(kind: &'static str, value: impl Into<i64>) -> Self {
        Self {
            kind,
            value: OperandValue::Integer(value.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instruction {
    pub offset: usize,
    pub size: usize,
    pub opcode: u8,
    pub name: &'static str,
    pub operands: Vec<Operand>,
    pub targets: Vec<i64>,
}

fn s24(reader: &mut Reader<'_>) -> Result<i32, String> {
    let raw = reader.take(3)?;
    let lead = (raw[2] as i8) >> 7;
    Ok(i32::from_le_bytes([raw[0], raw[1], raw[2], lead as u8]))
}

fn target(base: usize, displacement: i32) -> Result<i64, String> {
    i64::try_from(base)
        .ok()
        .and_then(|base| base.checked_add(i64::from(displacement)))
        .ok_or_else(|| "Branch target is outside the supported offset range".to_owned())
}

fn read_operands(
    reader: &mut Reader<'_>,
    offset: usize,
    encodings: &[OperandEncoding],
) -> Result<(Vec<Operand>, Vec<i64>), String> {
    let mut operands = Vec::with_capacity(encodings.len());
    let mut targets = Vec::new();
    for encoding in encodings {
        let operand = match encoding {
            OperandEncoding::Branch => {
                let relative = s24(reader)?;
                targets.push(target(reader.position, relative)?);
                Operand::integer("branch", relative)
            }
            OperandEncoding::Byte => Operand::integer("u8", reader.u8()?),
            OperandEncoding::SignedByte => Operand::integer("s8", reader.u8()? as i8),
            // Assembler output can sign-extend this literal through all five bytes.
            OperandEncoding::Short => Operand::integer("short", reader.s32()?),
            OperandEncoding::U30(kind) => Operand::integer(kind, reader.u30()? as i64),
            OperandEncoding::Switch => {
                let default = s24(reader)?;
                let count = reader.u30()? + 1;
                if count > reader.remaining() / 3 {
                    return Err("Truncated switch case table".to_owned());
                }
                let mut cases = Vec::with_capacity(count);
                targets.push(target(offset, default)?);
                for _ in 0..count {
                    let relative = s24(reader)?;
                    cases.push(relative);
                    targets.push(target(offset, relative)?);
                }
                operands.push(Operand::integer("default", default));
                Operand {
                    kind: "cases",
                    value: OperandValue::Cases(cases),
                }
            }
        };
        operands.push(operand);
    }
    Ok((operands, targets))
}

/// Decode method bytecode without executing instructions or dereferencing ABC pools.
pub fn decode(code: &[u8], validate_branches: bool) -> Result<Vec<Instruction>, String> {
    let mut reader = Reader::new(code);
    let mut instructions = Vec::new();
    while reader.remaining() != 0 {
        let offset = reader.position;
        let opcode = reader.u8()?;
        let (name, encodings) = schema(opcode)
            .ok_or_else(|| format!("Unsupported opcode {opcode:#04x} at byte {offset}"))?;
        let (operands, targets) = read_operands(&mut reader, offset, encodings)
            .map_err(|error| format!("{name} at byte {offset}: {error}"))?;
        instructions.push(Instruction {
            offset,
            size: reader.position - offset,
            opcode,
            name,
            operands,
            targets,
        });
    }
    if validate_branches {
        for instruction in &instructions {
            for &target in &instruction.targets {
                let exists = usize::try_from(target).is_ok_and(|target| {
                    instructions
                        .binary_search_by_key(&target, |candidate| candidate.offset)
                        .is_ok()
                });
                if !exists {
                    return Err(format!(
                        "{} at byte {} targets non-instruction byte {target}",
                        instruction.name, instruction.offset
                    ));
                }
            }
        }
    }
    Ok(instructions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_signed_literals_and_pool_indices() -> Result<(), String> {
        let code = [
            0x24, 0x80, 0x25, 0xff, 0xff, 0xff, 0xff, 0x0f, 0x2c, 0x81, 0x01,
        ];
        let decoded = decode(&code, true)?;
        assert_eq!(decoded[0].operands, [Operand::integer("s8", -128)]);
        assert_eq!(decoded[1].operands, [Operand::integer("short", -1)]);
        assert_eq!(decoded[2].operands, [Operand::integer("string", 129)]);
        assert_eq!(decoded[2].offset, 8);
        Ok(())
    }

    #[test]
    fn uses_the_end_of_a_branch_and_the_start_of_a_switch() -> Result<(), String> {
        let code = [
            0x10, 0x00, 0x00, 0x00, 0x1b, 0xfc, 0xff, 0xff, 0x00, 0x08, 0x00, 0x00, 0x47,
        ];
        let decoded = decode(&code, true)?;
        assert_eq!(decoded[0].targets, [4]);
        assert_eq!(decoded[1].targets, [0, 12]);
        assert_eq!(decoded[1].operands[0], Operand::integer("default", -4));
        assert_eq!(decoded[1].operands[1].value, OperandValue::Cases(vec![8]));
        Ok(())
    }

    #[test]
    fn reports_invalid_branch_and_truncated_operands() -> Result<(), String> {
        let branch = [0x10, 0xfb, 0xff, 0xff];
        assert_eq!(decode(&branch, false)?[0].targets, [-1]);
        assert_eq!(
            decode(&branch, true),
            Err("jump at byte 0 targets non-instruction byte -1".into())
        );
        assert_eq!(
            decode(&[0x1b, 0, 0, 0, 0], true),
            Err("lookupswitch at byte 0: Truncated switch case table".into())
        );
        assert_eq!(
            decode(&[0x00], true),
            Err("Unsupported opcode 0x00 at byte 0".into())
        );
        Ok(())
    }
}
