//! Reconstruct a supported SWF container using a bounded symbolic constructor.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::Swf;
use crate::abc::{AbcIndex, Instance, Reader, Result, TraitData};
use crate::analysis::checked_method;
use crate::instructions::{Instruction, OperandValue};
use crate::swf::Tags;

const LIMIT: usize = 32 * 1024 * 1024;
const INSTRUCTION_LIMIT: usize = 200_000;
const STACK_LIMIT: usize = 4096;
type Text = Rc<[u8]>;
type Helpers = HashMap<Text, Text>;

struct Binaries<'a> {
    exports: HashMap<Text, u16>,
    data: HashMap<u16, &'a [u8]>,
}

impl<'a> Binaries<'a> {
    fn parse(tags: &'a Tags<'_>) -> Result<Self> {
        let mut exports = HashMap::new();
        let mut data = HashMap::new();
        for (kind, range) in &tags.entries {
            let payload = &tags.body[range.clone()];
            match kind {
                87 => {
                    let Some([lo, hi, ..]) = payload.first_chunk::<6>() else {
                        return Err("Truncated DefineBinaryData".into());
                    };
                    let identifier = u16::from_le_bytes([*lo, *hi]);
                    if data.insert(identifier, &payload[6..]).is_some() {
                        return Err("Duplicate binary character ID".into());
                    }
                }
                76 => {
                    let mut reader = Reader::new(payload);
                    for _ in 0..read_u16(&mut reader)? {
                        let identifier = read_u16(&mut reader)?;
                        let start = reader.position;
                        while reader.u8()? != 0 {}
                        let name = &payload[start..reader.position - 1];
                        std::str::from_utf8(name)
                            .map_err(|_| "Invalid UTF-8 in exported symbol")?;
                        if exports.insert(Rc::from(name), identifier).is_some() {
                            return Err("Duplicate exported symbol".into());
                        }
                    }
                    if reader.remaining() != 0 {
                        return Err("Trailing SymbolClass bytes".into());
                    }
                }
                _ => {}
            }
        }
        exports.retain(|_, identifier| data.contains_key(identifier));
        if exports.is_empty() {
            return Err("Container has no exported binary blocks".into());
        }
        Ok(Self { exports, data })
    }
}

fn read_u16(reader: &mut Reader<'_>) -> Result<u16> {
    let bytes = reader
        .take(2)?
        .try_into()
        .map_err(|_| "Truncated 16-bit value")?;
    Ok(u16::from_le_bytes(bytes))
}

fn normalized_method(index: &AbcIndex<'_>, method: usize) -> Result<Vec<Instruction>> {
    let mut code = checked_method(index, method)?;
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
    Ok(code)
}

fn integer(op: &Instruction, position: usize) -> Result<i64> {
    match op.operands.get(position).map(|operand| &operand.value) {
        Some(OperandValue::Integer(value)) => Ok(*value),
        _ => Err(format!("Expected integer operand at {}", op.offset)),
    }
}

fn index_operand(op: &Instruction, position: usize) -> Result<usize> {
    usize::try_from(integer(op, position)?).map_err(|_| format!("Invalid operand at {}", op.offset))
}

fn multiname_operand(op: &Instruction) -> Result<usize> {
    let position = op
        .operands
        .iter()
        .position(|operand| operand.kind == "multiname");
    index_operand(
        op,
        position.ok_or_else(|| format!("Missing property operand at {}", op.offset))?,
    )
}

fn member(index: &AbcIndex<'_>, op: &Instruction) -> Result<Text> {
    Ok(Rc::from(index.name(multiname_operand(op)?)?.as_ref()))
}

fn string<'a>(index: &AbcIndex<'a>, op: &Instruction) -> Result<&'a [u8]> {
    let position = index_operand(op, 0)?;
    index
        .strings
        .get(position)
        .copied()
        .ok_or_else(|| format!("Invalid string index: {position}"))
}

fn number(index: &AbcIndex<'_>, op: &Instruction) -> Result<Option<i64>> {
    match op.name {
        "pushbyte" | "pushshort" => Ok(Some(integer(op, 0)?)),
        "pushint" => {
            let position = index_operand(op, 0)?;
            index
                .ints
                .get(position)
                .map(|&value| Some(i64::from(value)))
                .ok_or_else(|| format!("Invalid integer index: {position}"))
        }
        _ => Ok(None),
    }
}

fn character_at(bytes: &[u8], mut position: usize) -> Option<&[u8]> {
    for chunk in bytes.utf8_chunks() {
        for (offset, character) in chunk.valid().char_indices() {
            if position == 0 {
                return Some(&chunk.valid().as_bytes()[offset..offset + character.len_utf8()]);
            }
            position -= 1;
        }
        if position < chunk.invalid().len() {
            return Some(&chunk.invalid()[position..position + 1]);
        }
        position -= chunk.invalid().len();
    }
    None
}

fn character_helpers(index: &AbcIndex<'_>, class: &Instance) -> Result<Helpers> {
    if !index.bodies.contains_key(&class.initializer) {
        return Ok(HashMap::new());
    }
    let mut pools = HashMap::new();
    let code = normalized_method(index, class.initializer)?;
    const POOL: [&str; 11] = [
        "findproperty",
        "pushstring",
        "dup",
        "setlocal_1",
        "pushstring",
        "getproperty",
        "getlocal_1",
        "pushstring",
        "call",
        "kill",
        "initproperty",
    ];
    for sequence in code.windows(POOL.len()) {
        if !sequence.iter().map(|op| op.name).eq(POOL) {
            continue;
        }
        let key = member(index, &sequence[0])?;
        if key == member(index, &sequence[10])?
            && string(index, &sequence[4])? == b"split"
            && string(index, &sequence[7])?.is_empty()
            && integer(&sequence[8], 0)? == 1
        {
            pools.insert(key, string(index, &sequence[1])?);
        }
    }

    let trait_methods =
        class
            .traits
            .iter()
            .chain(&class.static_traits)
            .filter_map(|member| match (member.kind, &member.data) {
                (1..=3, TraitData::Pair(_, method)) => Some((*method, Some(member.name))),
                _ => None,
            });
    let mut helpers = HashMap::new();
    let mut seen = HashSet::new();
    for (method, name) in
        trait_methods.chain([(class.constructor, None), (class.initializer, None)])
    {
        if !seen.insert(method)
            || !index.methods[method].params.is_empty()
            || !index.bodies.contains_key(&method)
        {
            continue;
        }
        let code = normalized_method(index, method)?;
        let [first, scope, lexical, position, property, returned] = code.as_slice() else {
            continue;
        };
        if [
            first.name,
            scope.name,
            lexical.name,
            property.name,
            returned.name,
        ] != [
            "getlocal_0",
            "pushscope",
            "getlex",
            "getproperty",
            "returnvalue",
        ] {
            continue;
        }
        let Some(pool) = pools.get(&member(index, lexical)?) else {
            continue;
        };
        let Some(position) = number(index, position)? else {
            continue;
        };
        let character = usize::try_from(position)
            .ok()
            .and_then(|position| character_at(pool, position))
            .ok_or("Container character index out of range")?;
        let name: Text = match name {
            Some(name) => Rc::from(index.name(name)?.as_ref()),
            None if method == class.constructor => Rc::from(&b"<constructor>"[..]),
            None => Rc::from(&b"<initializer>"[..]),
        };
        helpers.insert(name, Rc::from(character));
    }
    Ok(helpers)
}

#[derive(Clone)]
enum Value {
    Symbol(usize),
    Bound { receiver: usize, name: Text },
    Text(Text),
    Integer,
    Boolean,
    Null,
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Symbol(_) => "Symbol",
            Self::Bound { .. } => "Bound",
            Self::Text(_) => "str",
            Self::Integer => "int",
            Self::Boolean => "bool",
            Self::Null => "NoneType",
        }
    }
}

enum Kind<'a> {
    This,
    Class(Text),
    Binary(u16),
    Buffer { chunks: Vec<&'a [u8]>, size: usize },
    Loader,
    LoaderContext,
    LoaderInfo,
}

struct Symbol<'a> {
    kind: Kind<'a>,
    properties: HashMap<Text, Value>,
}

struct Constructor<'a, 'b> {
    index: &'a AbcIndex<'a>,
    binaries: &'b Binaries<'b>,
    helpers: &'b Helpers,
    stack: Vec<Value>,
    symbols: Vec<Symbol<'b>>,
    locals: HashMap<usize, Value>,
    output: Option<Vec<u8>>,
    output_count: usize,
}

impl<'a, 'b> Constructor<'a, 'b> {
    const THIS: usize = 0;

    fn new(index: &'a AbcIndex<'a>, binaries: &'b Binaries<'b>, helpers: &'b Helpers) -> Self {
        let mut constructor = Self {
            index,
            binaries,
            helpers,
            stack: Vec::new(),
            symbols: Vec::new(),
            locals: HashMap::new(),
            output: None,
            output_count: 0,
        };
        let this = constructor.create(Kind::This);
        constructor.locals.insert(0, this);
        constructor
    }

    fn create(&mut self, kind: Kind<'b>) -> Value {
        let id = self.symbols.len();
        self.symbols.push(Symbol {
            kind,
            properties: HashMap::new(),
        });
        Value::Symbol(id)
    }

    fn pop(&mut self) -> Result<Value> {
        self.stack
            .pop()
            .ok_or_else(|| "Container symbolic stack underflow".into())
    }

    fn arguments(&mut self, count: usize) -> Result<Vec<Value>> {
        let split = self
            .stack
            .len()
            .checked_sub(count)
            .ok_or("Container argument stack underflow")?;
        Ok(self.stack.split_off(split))
    }

    fn property_name(&mut self, op: &Instruction) -> Result<Text> {
        let index = multiname_operand(op)?;
        match self
            .index
            .multinames
            .get(index)
            .and_then(Option::as_ref)
            .map(|name| name.kind)
        {
            Some(27 | 28) => match self.pop()? {
                Value::Text(name) => Ok(name),
                _ => Err("Unknown dynamic container property".into()),
            },
            Some(7 | 13) => member(self.index, op),
            _ => Err("Unsupported container property namespace".into()),
        }
    }

    fn property_receiver(&mut self, op: &Instruction) -> Result<usize> {
        match self.pop()? {
            Value::Symbol(id) => Ok(id),
            other => Err(format!(
                "Invalid container property receiver at {}: {}",
                op.offset,
                other.type_name()
            )),
        }
    }

    fn invoke(&mut self, receiver: Value, name: &[u8], args: &[Value]) -> Result<Value> {
        if matches!(receiver, Value::Symbol(Self::THIS))
            && args.is_empty()
            && let Some(character) = self.helpers.get(name)
        {
            return Ok(Value::Text(Rc::clone(character)));
        }
        if name == b"flash.utils::getDefinitionByName"
            && let [Value::Text(name)] = args
        {
            // The class reference is symbolic and is resolved only by `construct`.
            return Ok(self.create(Kind::Class(Rc::clone(name))));
        }
        if name == b"int" {
            match args {
                [Value::Text(value)] => {
                    validate_int(value)?;
                    return Ok(Value::Integer);
                }
                [Value::Integer | Value::Boolean] => return Ok(Value::Integer),
                _ => {}
            }
        }
        let Value::Symbol(receiver) = receiver else {
            return Err("Unsupported container call receiver".into());
        };
        if matches!(self.symbols[receiver].kind, Kind::Buffer { .. })
            && name == b"writeBytes"
            && args.len() == 1
        {
            let [Value::Symbol(chunk)] = args else {
                return Err("writeBytes source is not an exported binary".into());
            };
            let Kind::Binary(identifier) = self.symbols[*chunk].kind else {
                return Err("writeBytes source is not an exported binary".into());
            };
            let raw = self.binaries.data[&identifier];
            if let Kind::Buffer { chunks, size } = &mut self.symbols[receiver].kind {
                *size += raw.len();
                if *size > LIMIT {
                    return Err("Reconstructed container exceeds size limit".into());
                }
                chunks.push(raw);
            }
            return Ok(Value::Null);
        }
        if matches!(self.symbols[receiver].kind, Kind::Loader)
            && name == b"loadBytes"
            && matches!(args.len(), 1 | 2)
        {
            let Value::Symbol(buffer) = args[0] else {
                return Err("loadBytes source is not a reconstructed buffer".into());
            };
            let Kind::Buffer { chunks, .. } = &self.symbols[buffer].kind else {
                return Err("loadBytes source is not a reconstructed buffer".into());
            };
            self.output_count += 1;
            if self.output_count == 1 {
                self.output = Some(chunks.concat());
            }
            return Ok(Value::Null);
        }
        if (receiver == Self::THIS && name == b"addChild") || name == b"addEventListener" {
            return Ok(Value::Null);
        }
        if name == b"clear"
            && args.is_empty()
            && let Kind::Buffer { chunks, size } = &mut self.symbols[receiver].kind
        {
            chunks.clear();
            *size = 0;
            return Ok(Value::Null);
        }
        Err(format!(
            "Unsupported symbolic container call: {}",
            String::from_utf8_lossy(name)
        ))
    }

    fn construct(&mut self, args: &[Value], value: Value) -> Result<Value> {
        let Value::Symbol(class) = value else {
            return Err("Unsupported container construction".into());
        };
        let Kind::Class(name) = &self.symbols[class].kind else {
            return Err("Unsupported container construction".into());
        };
        if !args.is_empty() {
            return Err("Unsupported container construction".into());
        }
        let kind = if let Some(&identifier) = self.binaries.exports.get(name) {
            Kind::Binary(identifier)
        } else {
            match name.as_ref() {
                b"flash.utils.ByteArray" => Kind::Buffer {
                    chunks: Vec::new(),
                    size: 0,
                },
                b"flash.display.Loader" => Kind::Loader,
                b"flash.system.LoaderContext" => Kind::LoaderContext,
                _ => {
                    return Err(format!(
                        "Unsupported container class: {}",
                        String::from_utf8_lossy(name)
                    ));
                }
            }
        };
        Ok(self.create(kind))
    }

    fn run(mut self, constructor: usize) -> Result<Vec<u8>> {
        let code = normalized_method(self.index, constructor)?;
        if code.len() > INSTRUCTION_LIMIT {
            return Err("Container instruction limit exceeded".into());
        }
        for op in &code {
            match op.name {
                "getlocal" | "getlocal_0" | "getlocal_1" | "getlocal_2" | "getlocal_3" => {
                    let local = local_index(op, "getlocal_")?;
                    let value = self.locals.get(&local).ok_or("Unknown container local")?;
                    self.stack.push(value.clone());
                }
                "setlocal" | "setlocal_0" | "setlocal_1" | "setlocal_2" | "setlocal_3" => {
                    let local = local_index(op, "setlocal_")?;
                    let value = self.pop()?;
                    self.locals.insert(local, value);
                }
                "kill" => {
                    self.locals.remove(&index_operand(op, 0)?);
                }
                "pushscope" | "pop" => {
                    self.pop()?;
                }
                "dup" => {
                    let value = self
                        .stack
                        .last()
                        .ok_or("Container symbolic stack underflow")?;
                    self.stack.push(value.clone());
                }
                "pushstring" => self
                    .stack
                    .push(Value::Text(Rc::from(string(self.index, op)?))),
                "pushbyte" | "pushshort" | "pushint" => self.stack.push(Value::Integer),
                "pushtrue" | "pushfalse" => self.stack.push(Value::Boolean),
                "pushnull" => self.stack.push(Value::Null),
                "getlex" | "findpropstrict" | "findproperty" => {
                    let class = self.create(Kind::Class(member(self.index, op)?));
                    self.stack.push(class);
                }
                "add" => {
                    let right = self.pop()?;
                    let left = self.pop()?;
                    let (Value::Text(left), Value::Text(right)) = (left, right) else {
                        return Err("Nonliteral container concatenation".into());
                    };
                    if codepoint_count(&left) + codepoint_count(&right) > LIMIT {
                        return Err("Container string limit exceeded".into());
                    }
                    self.stack.push(Value::Text(Rc::from(
                        [left.as_ref(), right.as_ref()].concat(),
                    )));
                }
                "initproperty" | "setproperty" => {
                    let value = self.pop()?;
                    let key = self.property_name(op)?;
                    let receiver = self.property_receiver(op)?;
                    self.symbols[receiver].properties.insert(key, value);
                }
                "getproperty" => {
                    let key = self.property_name(op)?;
                    let receiver = self.property_receiver(op)?;
                    if matches!(self.symbols[receiver].kind, Kind::Loader)
                        && key.as_ref() == b"contentLoaderInfo"
                        && !self.symbols[receiver].properties.contains_key(&key)
                    {
                        let info = self.create(Kind::LoaderInfo);
                        self.symbols[receiver]
                            .properties
                            .insert(Rc::clone(&key), info);
                    }
                    let value = self.symbols[receiver]
                        .properties
                        .get(&key)
                        .cloned()
                        .unwrap_or(Value::Bound {
                            receiver,
                            name: key,
                        });
                    self.stack.push(value);
                }
                "constructsuper" => {
                    self.arguments(argument_count(op)?)?;
                    self.pop()?;
                }
                "construct" => {
                    let args = self.arguments(argument_count(op)?)?;
                    let class = self.pop()?;
                    let value = self.construct(&args, class)?;
                    self.stack.push(value);
                }
                "callproperty" | "callpropvoid" => {
                    let args = self.arguments(argument_count(op)?)?;
                    let key = self.property_name(op)?;
                    let receiver = self.pop()?;
                    let result = self.invoke(receiver, &key, &args)?;
                    if op.name == "callproperty" {
                        self.stack.push(result);
                    }
                }
                "call" => {
                    let args = self.arguments(index_operand(op, 0)?)?;
                    let receiver = self.pop()?;
                    let function = self.pop()?;
                    let (
                        Value::Symbol(receiver),
                        Value::Bound {
                            receiver: bound,
                            name,
                        },
                    ) = (receiver, function)
                    else {
                        return Err("Unknown container callable".into());
                    };
                    if bound != receiver {
                        return Err("Unknown container callable".into());
                    }
                    let result = self.invoke(Value::Symbol(receiver), &name, &args)?;
                    self.stack.push(result);
                }
                "returnvoid" => break,
                _ => return Err(format!("Unsupported container instruction: {}", op.name)),
            }
            if self.stack.len() > STACK_LIMIT {
                return Err("Container symbolic stack limit exceeded".into());
            }
        }
        if self.output_count != 1 {
            return Err("Expected exactly one reconstructed loadBytes buffer".into());
        }
        self.output
            .ok_or_else(|| "Expected exactly one reconstructed loadBytes buffer".into())
    }
}

fn local_index(op: &Instruction, prefix: &str) -> Result<usize> {
    match op.name.strip_prefix(prefix) {
        Some(local) => local
            .parse()
            .map_err(|_| format!("Invalid container local at {}", op.offset)),
        None => index_operand(op, 0),
    }
}

fn argument_count(op: &Instruction) -> Result<usize> {
    let position = op
        .operands
        .len()
        .checked_sub(1)
        .ok_or("Missing container argument count")?;
    index_operand(op, position)
}

fn codepoint_count(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + chunk.invalid().len())
        .sum()
}

fn validate_int(bytes: &[u8]) -> Result<()> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        let text = text.trim();
        let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
        let mut digit = false;
        let mut valid = true;
        for character in unsigned.chars() {
            if character.is_ascii_digit() {
                digit = true;
            } else if character == '_' && digit {
                digit = false;
            } else {
                valid = false;
                break;
            }
        }
        if valid && digit {
            return Ok(());
        }
    }
    Err(format!(
        "invalid literal for int() with base 10: {:?}",
        String::from_utf8_lossy(bytes)
    ))
}

fn reconstruct(binaries: &Binaries<'_>, blocks: &[AbcIndex<'_>]) -> Result<Vec<u8>> {
    let mut candidate = None;
    let mut count = 0;
    for index in blocks {
        for class in &index.classes {
            let helpers = character_helpers(index, class)?;
            if !helpers.is_empty() && index.bodies.contains_key(&class.constructor) {
                count += 1;
                if candidate.is_none() {
                    candidate = Some((index, class.constructor, helpers));
                }
            }
        }
    }
    let Some((index, constructor, helpers)) = candidate.filter(|_| count == 1) else {
        return Err("No unique supported container constructor".into());
    };
    let game = Constructor::new(index, binaries, &helpers).run(constructor)?;
    if Swf::parse(&game)?.indexes()?.is_empty() {
        return Err("Reconstructed game has no ABC".into());
    }
    Ok(game)
}

/// Reconstruct an exported SWF from a supported container without executing bytecode.
pub fn unpack_swf(data: &[u8]) -> Result<Vec<u8>> {
    let swf = Swf::parse(data)?;
    let binaries = Binaries::parse(swf.tags())?;
    reconstruct(&binaries, &swf.indexes()?)
}

/// Reuse a parsed container and its ABC indexes when handling a previously inspected input.
pub fn unpack_container(swf: &Swf<'_>, blocks: &[AbcIndex<'_>]) -> Result<Vec<u8>> {
    reconstruct(&Binaries::parse(swf.tags())?, blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_pool_uses_unicode_codepoints_and_preserves_invalid_bytes() {
        let pool = b"a\xc3\xb1\xf0\x9f\x98\x80\xffz";
        assert_eq!(character_at(pool, 1), Some("ñ".as_bytes()));
        assert_eq!(character_at(pool, 2), Some("😀".as_bytes()));
        assert_eq!(character_at(pool, 3), Some(&[0xff][..]));
        assert_eq!(character_at(pool, 5), None);
    }
}
