//! Resolve straight-line numeric bytecode expressions with an explicit opcode allowlist.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

use super::{arg, integer};
use crate::abc::{AbcIndex, Instance, TraitData};
use crate::analysis::checked_method;
use crate::instructions::Instruction;

#[derive(Debug, Clone, PartialEq)]
pub enum Constant {
    Unknown,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Bytes(Vec<u8>),
    Class(String),
}

impl Constant {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
            Self::Int(value) => value.to_f64().filter(|value| value.is_finite()),
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.to_int()?.to_i64()
    }

    pub fn equals_i64(&self, target: i64) -> bool {
        self.numeric_eq(&Self::Int(target.into()))
    }

    pub(super) fn numeric_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float(left), Self::Float(right)) => left == right,
            (Self::Float(value), other) | (other, Self::Float(value)) => {
                value.fract() == 0.0
                    && BigInt::from_f64(*value).is_some_and(|value| other.to_int() == Some(value))
            }
            (left, right) => left
                .to_int()
                .is_some_and(|value| right.to_int() == Some(value)),
        }
    }

    fn to_int(&self) -> Option<BigInt> {
        match self {
            Self::Bool(value) => Some(u8::from(*value).into()),
            Self::Int(value) => Some(value.clone()),
            Self::Float(value) => BigInt::from_f64(*value),
            _ => None,
        }
    }

    fn low_u32(&self) -> Option<u32> {
        (self.to_int()? & BigInt::from(u32::MAX)).to_u32()
    }

    fn truth(&self) -> Self {
        match self {
            Self::Bool(value) => Self::Bool(*value),
            Self::Int(value) => Self::Bool(*value != BigInt::default()),
            Self::Float(value) => Self::Bool(*value != 0.0 && !value.is_nan()),
            Self::Bytes(value) => Self::Bool(!value.is_empty()),
            _ => Self::Unknown,
        }
    }
}

pub struct Constants<'index, 'data> {
    index: &'index AbcIndex<'data>,
    fields: Assignments,
    active_fields: HashSet<(String, String)>,
    active_calls: HashSet<(String, String)>,
    code: HashMap<usize, Option<Rc<[Instruction]>>>,
}

type Assignments = HashMap<(String, String), Constant>;

#[derive(Default)]
struct Evaluation {
    stack: Vec<Constant>,
    value: Option<Constant>,
    assigned: Assignments,
}

impl<'index, 'data> Constants<'index, 'data> {
    pub fn new(index: &'index AbcIndex<'data>) -> Self {
        Self {
            index,
            fields: HashMap::new(),
            active_fields: HashSet::new(),
            active_calls: HashSet::new(),
            code: HashMap::new(),
        }
    }

    pub fn field(&mut self, owner: &str, name: &str) -> Constant {
        let key = (owner.to_owned(), name.to_owned());
        if let Some(value) = self.fields.get(&key) {
            return value.clone();
        }
        let Some(cls) = unique_class(self.index, owner) else {
            return Constant::Unknown;
        };
        if self.active_fields.len() + self.active_calls.len() >= 256
            || !self.active_fields.insert(key.clone())
        {
            return Constant::Unknown;
        }
        if let Some(code) = self.method_code(cls.initializer)
            && let Some(result) = self.evaluate(cls, &code, &[], true)
        {
            self.fields.extend(result.assigned);
        }
        self.active_fields.remove(&key);
        self.fields.get(&key).cloned().unwrap_or(Constant::Unknown)
    }

    pub fn call(&mut self, owner: &str, name: &str, args: &[Constant]) -> Constant {
        if let [value] = args {
            if owner == "Boolean" && name == "Boolean" {
                return value.truth();
            }
            if matches!(owner, "int" | "uint" | "Number") {
                return Self::cast(owner, value);
            }
        }
        self.call_helper(owner, name, args)
            .unwrap_or(Constant::Unknown)
    }

    fn call_helper(&mut self, owner: &str, name: &str, args: &[Constant]) -> Option<Constant> {
        let index = self.index;
        let class = unique_class(index, owner)?;
        let mut matches = class.static_traits.iter().filter_map(|item| {
            let TraitData::Pair(_, id) = item.data else {
                return None;
            };
            (matches!(item.kind, 1 | 2) && index.name(item.name).ok()?.as_ref() == name.as_bytes())
                .then_some(id)
        });
        let method = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let code = self.method_code(method)?;
        let key = (owner.to_owned(), name.to_owned());
        if self.active_fields.len() + self.active_calls.len() >= 256
            || !self.active_calls.insert(key.clone())
        {
            return None;
        }
        let result = self
            .evaluate(class, &code, args, false)
            .and_then(|result| result.value);
        self.active_calls.remove(&key);
        result
    }

    pub fn cast(kind: &str, value: &Constant) -> Constant {
        if kind == "Number" {
            return value.as_f64().map_or(Constant::Unknown, Constant::Float);
        }
        value.low_u32().map_or(Constant::Unknown, |bits| {
            Constant::Int(if kind == "int" {
                (bits as i32).into()
            } else {
                bits.into()
            })
        })
    }

    pub fn expression(&mut self, cls: &Instance, code: &[Instruction]) -> Constant {
        let Some(result) = self.evaluate(cls, code, &[], false) else {
            return Constant::Unknown;
        };
        result
            .value
            .or_else(|| {
                if let [item] = result.stack.as_slice() {
                    Some(item.clone())
                } else {
                    None
                }
            })
            .unwrap_or(Constant::Unknown)
    }

    pub fn stack_expression(
        &mut self,
        cls: &Instance,
        code: &[Instruction],
    ) -> Option<Vec<Constant>> {
        let result = self.evaluate(cls, code, &[], false)?;
        result.value.is_none().then_some(result.stack)
    }

    fn method_code(&mut self, id: usize) -> Option<Rc<[Instruction]>> {
        self.code
            .entry(id)
            .or_insert_with(|| {
                let mut code = checked_method(self.index, id).ok()?;
                code.retain(|op| {
                    !matches!(
                        op.name,
                        "debug"
                            | "debugline"
                            | "debugfile"
                            | "bkptline"
                            | "bkpt"
                            | "timestamp"
                            | "nop"
                            | "label"
                    )
                });
                Some(Rc::from(code))
            })
            .clone()
    }

    fn evaluate(
        &mut self,
        cls: &Instance,
        code: &[Instruction],
        args: &[Constant],
        initializer: bool,
    ) -> Option<Evaluation> {
        use Constant::*;
        let index = self.index;
        let class_name = name(index, cls.name)?;
        let mut declared = HashSet::new();
        let mut assigned = Assignments::new();
        for item in &cls.static_traits {
            let TraitData::Slot {
                value, value_kind, ..
            } = item.data
            else {
                continue;
            };
            let field = name(index, item.name)?;
            declared.insert(field.clone());
            if initializer
                && let Some(literal) = value_kind.and_then(|kind| constant_pool(index, kind, value))
            {
                assigned.insert((class_name.clone(), field), literal);
            }
        }

        let mut locals = HashMap::from([(0, Class(class_name.clone()))]);
        locals.extend(
            args.iter()
                .cloned()
                .enumerate()
                .map(|(i, value)| (i + 1, value)),
        );
        let mut stack = Vec::new();
        let pop = |stack: &mut Vec<Constant>| stack.pop().unwrap_or(Unknown);
        for op in code {
            match op.name {
                "pushscope" | "pop" => {
                    pop(&mut stack);
                }
                "getlocal" | "getlocal_0" | "getlocal_1" | "getlocal_2" | "getlocal_3" => {
                    stack.push(locals.get(&local_number(op)?).cloned().unwrap_or(Unknown));
                }
                "setlocal" | "setlocal_0" | "setlocal_1" | "setlocal_2" | "setlocal_3" => {
                    locals.insert(local_number(op)?, pop(&mut stack));
                }
                "getlex" | "findpropstrict" | "findproperty" => {
                    let member = member(index, op)?;
                    let owner = if op.name != "getlex" && declared.contains(&member) {
                        class_name.clone()
                    } else {
                        member
                    };
                    stack.push(Class(owner));
                }
                "pushbyte" | "pushshort" | "pushint" | "pushuint" | "pushdouble" | "pushstring"
                | "pushtrue" | "pushfalse" => {
                    stack.push(instruction_literal(index, op)?);
                }
                "dup" => stack.push(stack.last().cloned().unwrap_or(Unknown)),
                "swap" => {
                    let right = pop(&mut stack);
                    let left = pop(&mut stack);
                    stack.extend([right, left]);
                }
                "getproperty" => {
                    let owner = pop(&mut stack);
                    let field = member(index, op)?;
                    let value = match owner {
                        Class(owner) => assigned
                            .get(&(owner.clone(), field.clone()))
                            .cloned()
                            .unwrap_or_else(|| self.field(&owner, &field)),
                        _ => Unknown,
                    };
                    stack.push(value);
                }
                "setproperty" | "initproperty" if initializer => {
                    let value = pop(&mut stack);
                    let Class(owner) = pop(&mut stack) else {
                        return None;
                    };
                    if matches!(value, Class(_)) {
                        return None;
                    }
                    assigned.insert((owner, member(index, op)?), value);
                }
                "callproperty" | "callpropvoid" => {
                    let count = arg(op, op.operands.len().checked_sub(1)?).ok()?;
                    let values = stack.split_off(stack.len().checked_sub(count)?);
                    let owner = pop(&mut stack);
                    let value = match owner {
                        Class(owner) => self.call(&owner, &member(index, op)?, &values),
                        _ => Unknown,
                    };
                    if op.name == "callproperty" {
                        stack.push(value);
                    } else if value == Unknown {
                        return None;
                    }
                }
                "convert_i" | "convert_u" | "convert_d" | "coerce_i" | "coerce_u" | "coerce_d" => {
                    let value = pop(&mut stack);
                    stack.push(Self::cast(numeric_type(op.name), &value));
                }
                "coerce_a" => {}
                "negate" | "negate_i" => {
                    let value = pop(&mut stack);
                    stack.push(match value {
                        Float(value) => Float(-value),
                        other => other.to_int().map_or(Unknown, |value| Int(-value)),
                    });
                }
                "bitnot" => {
                    let value = pop(&mut stack);
                    stack.push(match value {
                        Unknown | Bytes(_) | Class(_) => Unknown,
                        value => Self::cast("int", &Int(!value.to_int()?)),
                    });
                }
                "add" | "subtract" | "multiply" | "divide" | "modulo" | "bitxor" | "bitand"
                | "bitor" | "lshift" | "rshift" | "urshift" | "add_i" | "subtract_i"
                | "multiply_i" => {
                    let right = pop(&mut stack);
                    let left = pop(&mut stack);
                    let value = binary(op.name, &left, &right)?;
                    stack.push(if op.name.ends_with("_i") {
                        Self::cast("int", &value)
                    } else {
                        value
                    });
                }
                "returnvalue" => {
                    return Some(Evaluation {
                        value: Some(pop(&mut stack)),
                        assigned,
                        stack,
                    });
                }
                "returnvoid" => {
                    return Some(Evaluation {
                        value: Some(Unknown),
                        assigned,
                        stack,
                    });
                }
                _ => return None,
            }
        }
        Some(Evaluation {
            stack,
            ..Evaluation::default()
        })
    }
}

fn name(index: &AbcIndex<'_>, id: usize) -> Option<String> {
    String::from_utf8(index.name(id).ok()?.into_owned()).ok()
}

fn member(index: &AbcIndex<'_>, op: &Instruction) -> Option<String> {
    let position = op
        .operands
        .iter()
        .position(|operand| operand.kind == "multiname")?;
    name(index, arg(op, position).ok()?)
}

fn unique_class<'index>(index: &'index AbcIndex<'_>, name: &str) -> Option<&'index Instance> {
    let [id] = index.class_names.get(name.as_bytes())?.as_slice() else {
        return None;
    };
    index.classes.get(*id)
}

fn local_number(op: &Instruction) -> Option<usize> {
    if let Some((_, slot)) = op.name.split_once('_') {
        slot.parse().ok()
    } else {
        arg(op, 0).ok()
    }
}

pub(super) fn numeric_type(opcode: &str) -> &str {
    if opcode.ends_with("_i") {
        "int"
    } else if opcode.ends_with("_u") {
        "uint"
    } else {
        "Number"
    }
}

pub(super) fn instruction_literal(index: &AbcIndex<'_>, op: &Instruction) -> Option<Constant> {
    let kind = match op.name {
        "pushbyte" | "pushshort" => return Some(Constant::Int(integer(op, 0).ok()?.into())),
        "pushtrue" | "pushfalse" => return Some(Constant::Bool(op.name == "pushtrue")),
        "pushint" => 3,
        "pushuint" => 4,
        "pushdouble" => 6,
        "pushstring" => 1,
        _ => return None,
    };
    constant_pool(index, kind, arg(op, 0).ok()?)
}

fn constant_pool(index: &AbcIndex<'_>, kind: u8, value: usize) -> Option<Constant> {
    Some(match kind {
        1 => Constant::Bytes(index.strings.get(value)?.to_vec()),
        3 => Constant::Int((*index.ints.get(value)?).into()),
        4 => Constant::Int((*index.uints.get(value)?).into()),
        6 => Constant::Float(*index.doubles.get(value)?),
        _ => return None,
    })
}

fn binary(opcode: &str, left: &Constant, right: &Constant) -> Option<Constant> {
    use Constant::*;
    if !matches!(left, Bool(_) | Int(_) | Float(_)) || !matches!(right, Bool(_) | Int(_) | Float(_))
    {
        return Some(Unknown);
    }
    let op = opcode.strip_suffix("_i").unwrap_or(opcode);
    let result = match op {
        "add" | "subtract" | "multiply"
            if !matches!(left, Float(_)) && !matches!(right, Float(_)) =>
        {
            let left = left.to_int()?;
            let right = right.to_int()?;
            Int(match op {
                "add" => left + right,
                "subtract" => left - right,
                _ => left * right,
            })
        }
        "add" => Float(left.as_f64()? + right.as_f64()?),
        "subtract" => Float(left.as_f64()? - right.as_f64()?),
        "multiply" => Float(left.as_f64()? * right.as_f64()?),
        "divide" | "modulo" => {
            let left = left.as_f64()?;
            let right = right.as_f64()?;
            if right == 0.0 || (op == "modulo" && left.is_infinite() && !right.is_nan()) {
                return None;
            }
            Float(if op == "divide" {
                left / right
            } else {
                left % right
            })
        }
        "rshift" => Int((left.low_u32()? as i32 >> (right.low_u32()? & 31)).into()),
        "urshift" => Int((left.low_u32()? >> (right.low_u32()? & 31)).into()),
        "lshift" => Int((left.low_u32()?.wrapping_shl(right.low_u32()? & 31) as i32).into()),
        "bitxor" => Int(((left.low_u32()? ^ right.low_u32()?) as i32).into()),
        "bitand" => Int(((left.low_u32()? & right.low_u32()?) as i32).into()),
        "bitor" => Int(((left.low_u32()? | right.low_u32()?) as i32).into()),
        _ => return None,
    };
    Some(result)
}
