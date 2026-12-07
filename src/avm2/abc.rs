//! Structural reader for AVM2 ABC files embedded in SWF movies.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use serde::{Serialize, Serializer};
use serde_json::value::RawValue;

pub type Result<T> = std::result::Result<T, String>;

pub struct Reader<'a> {
    data: &'a [u8],
    pub position: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.position)
    }

    pub fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let end = self.position.checked_add(size);
        let (bytes, end) = end
            .and_then(|end| self.data.get(self.position..end).map(|bytes| (bytes, end)))
            .ok_or_else(|| format!("Truncated data at byte {}: need {size}", self.position))?;
        self.position = end;
        Ok(bytes)
    }

    pub fn u8(&mut self) -> Result<u8> {
        let byte = self
            .data
            .get(self.position)
            .ok_or_else(|| format!("Truncated byte at {}", self.position))?;
        self.position += 1;
        Ok(*byte)
    }

    pub fn u32(&mut self) -> Result<u32> {
        let mut value = 0;
        for shift in [0, 7, 14, 21] {
            let byte = self.u8()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        let byte = self.u8()?;
        if byte & 0xf0 != 0 {
            return Err("Encoded integer exceeds 32 bits".into());
        }
        Ok(value | (u32::from(byte) << 28))
    }

    pub fn u30(&mut self) -> Result<usize> {
        let value = self.u32()?;
        if value >= 1 << 30 {
            return Err("Index exceeds 30 bits".into());
        }
        Ok(value as usize)
    }

    pub fn s32(&mut self) -> Result<i32> {
        let mut value = 0;
        for shift in [0, 7, 14, 21] {
            let byte = self.u8()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        // Signed pool entries may have sign-extension bits in the fifth byte.
        Ok((value | (u32::from(self.u8()? & 0x0f) << 28)) as i32)
    }

    fn count(&mut self) -> Result<usize> {
        let value = self.u30()?;
        if value > self.remaining() {
            return Err("Table count exceeds remaining input".into());
        }
        Ok(value)
    }

    fn vector(&mut self) -> Result<Vec<usize>> {
        let count = self.count()?;
        self.indexes(count)
    }

    fn indexes(&mut self, count: usize) -> Result<Vec<usize>> {
        (0..count).map(|_| self.u30()).collect()
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let size = self.u30()?;
        self.take(size)
    }

    fn pool<T>(&mut self, zero: T, mut read: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let count = self.count()?;
        let mut entries = vec![zero];
        for _ in 1..count {
            entries.push(read(self)?);
        }
        Ok(entries)
    }

    fn method(&mut self) -> Result<Method> {
        let count = self.count()?;
        let returns = self.u30()?;
        let params = self.indexes(count)?;
        let name = self.u30()?;
        let flags = self.u8()?;
        let mut optional = Vec::new();
        if flags & 8 != 0 {
            let size = self.count()?;
            if size > count {
                return Err("More optional values than parameters".into());
            }
            for _ in 0..size {
                optional.push((self.u30()?, self.u8()?));
            }
        }
        let param_names = if flags & 0x80 != 0 {
            self.indexes(count)?
        } else {
            Vec::new()
        };
        Ok(Method {
            returns,
            params,
            name,
            flags,
            optional,
            param_names,
        })
    }

    fn traits(&mut self) -> Result<Vec<Trait>> {
        let mut traits = Vec::new();
        for _ in 0..self.count()? {
            let name = self.u30()?;
            let flags = self.u8()?;
            let kind = flags & 15;
            let data = match kind {
                0 | 6 => {
                    let slot = self.u30()?;
                    let type_name = self.u30()?;
                    let value = self.u30()?;
                    let value_kind = (value != 0).then(|| self.u8()).transpose()?;
                    TraitData::Slot {
                        slot,
                        type_name,
                        value,
                        value_kind,
                    }
                }
                1..=5 => TraitData::Pair(self.u30()?, self.u30()?),
                _ => return Err(format!("Unknown trait kind {kind}")),
            };
            let metadata = if flags & 0x40 != 0 {
                self.vector()?
            } else {
                Vec::new()
            };
            traits.push(Trait {
                name,
                kind,
                attributes: flags >> 4,
                data,
                metadata,
            });
        }
        Ok(traits)
    }
}

#[derive(Debug)]
pub enum TraitData {
    Slot {
        slot: usize,
        type_name: usize,
        value: usize,
        value_kind: Option<u8>,
    },
    Pair(usize, usize),
}

#[derive(Debug)]
pub struct Trait {
    pub name: usize,
    pub kind: u8,
    pub attributes: u8,
    pub data: TraitData,
    pub metadata: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Method {
    pub returns: usize,
    pub params: Vec<usize>,
    pub name: usize,
    pub flags: u8,
    pub optional: Vec<(usize, u8)>,
    pub param_names: Vec<usize>,
}

#[derive(Debug)]
pub struct Body<'a> {
    pub method: usize,
    pub max_stack: usize,
    pub locals: usize,
    pub initial_scope: usize,
    pub max_scope: usize,
    pub code: &'a [u8],
    pub exceptions: Vec<[usize; 5]>,
    pub traits: Vec<Trait>,
}

#[derive(Debug)]
pub struct Instance {
    pub name: usize,
    pub parent: usize,
    pub flags: u8,
    pub protected: usize,
    pub interfaces: Vec<usize>,
    pub constructor: usize,
    pub traits: Vec<Trait>,
    pub initializer: usize,
    pub static_traits: Vec<Trait>,
}

#[derive(Debug)]
pub enum MultinameArgs {
    None,
    Single(usize),
    Pair(usize, usize),
    Generic(usize, Vec<usize>),
}

#[derive(Debug)]
pub struct Multiname {
    pub kind: u8,
    pub args: MultinameArgs,
}

#[derive(Debug)]
pub struct Metadata {
    pub name: usize,
    pub entries: Vec<(usize, usize)>,
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub class: usize,
    pub is_static: bool,
    pub trait_index: usize,
}

#[derive(Debug)]
pub struct AbcIndex<'a> {
    pub label: &'a [u8],
    pub minor: u16,
    pub major: u16,
    pub ints: Vec<i32>,
    pub uints: Vec<u32>,
    pub doubles: Vec<f64>,
    // Keep AVM2 strings as bytes so malformed UTF-8 remains distinguishable.
    pub strings: Vec<&'a [u8]>,
    pub namespaces: Vec<Option<(u8, usize)>>,
    pub namespace_sets: Vec<Vec<usize>>,
    pub multinames: Vec<Option<Multiname>>,
    pub methods: Vec<Method>,
    pub metadata: Vec<Metadata>,
    pub classes: Vec<Instance>,
    pub scripts: Vec<(usize, Vec<Trait>)>,
    pub bodies: BTreeMap<usize, Body<'a>>,
    pub body_order: Vec<usize>,
    pub class_names: HashMap<Vec<u8>, Vec<usize>>,
    pub members: HashMap<Vec<u8>, Vec<Member>>,
    pub methods_by_name: HashMap<Vec<u8>, Vec<Member>>,
}

impl<'a> AbcIndex<'a> {
    pub fn parse(data: &'a [u8], label: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let [minor_first, minor_second, major_first, major_second] =
            r.take(4)?.try_into().map_err(|_| "Truncated ABC version")?;
        let minor = u16::from_le_bytes([minor_first, minor_second]);
        let major = u16::from_le_bytes([major_first, major_second]);
        if major != 46 {
            return Err(format!("Unsupported ABC version {major}.{minor}"));
        }
        let ints = r.pool(0, Reader::s32)?;
        let uints = r.pool(0, Reader::u32)?;
        let doubles = r.pool(f64::NAN, |reader| {
            let bytes = reader.take(8)?.try_into().map_err(|_| "Truncated double")?;
            Ok(f64::from_le_bytes(bytes))
        })?;
        let strings = r.pool(&[][..], Reader::string)?;
        let namespaces = r.pool(None, |reader| {
            let kind = reader.u8()?;
            let name = reader.u30()?;
            if !matches!(kind, 5 | 8 | 0x16..=0x1a) {
                return Err(format!("Unknown namespace kind {kind:#x}"));
            }
            check(name, &strings, "namespace string")?;
            Ok(Some((kind, name)))
        })?;
        let namespace_sets = r.pool(Vec::new(), Reader::vector)?;
        let multinames = r.pool(None, |reader| {
            let kind = reader.u8()?;
            let args = match kind {
                7 | 13 | 9 | 14 => MultinameArgs::Pair(reader.u30()?, reader.u30()?),
                15 | 16 | 27 | 28 => MultinameArgs::Single(reader.u30()?),
                17 | 18 => MultinameArgs::None,
                29 => MultinameArgs::Generic(reader.u30()?, reader.vector()?),
                _ => return Err(format!("Unknown multiname kind {kind:#x}")),
            };
            Ok(Some(Multiname { kind, args }))
        })?;
        let methods = (0..r.count()?)
            .map(|_| r.method())
            .collect::<Result<Vec<_>>>()?;
        let mut metadata = Vec::new();
        for _ in 0..r.count()? {
            let name = r.u30()?;
            let count = r.count()?;
            let keys = r.indexes(count)?;
            let values = r.indexes(count)?;
            metadata.push(Metadata {
                name,
                entries: keys.into_iter().zip(values).collect(),
            });
        }
        let mut classes = Vec::new();
        for _ in 0..r.count()? {
            let name = r.u30()?;
            let parent = r.u30()?;
            let flags = r.u8()?;
            let protected = if flags & 8 != 0 { r.u30()? } else { 0 };
            classes.push(Instance {
                name,
                parent,
                flags,
                protected,
                interfaces: r.vector()?,
                constructor: r.u30()?,
                traits: r.traits()?,
                initializer: 0,
                static_traits: Vec::new(),
            });
        }
        for instance in &mut classes {
            instance.initializer = r.u30()?;
            instance.static_traits = r.traits()?;
        }
        let scripts = (0..r.count()?)
            .map(|_| Ok((r.u30()?, r.traits()?)))
            .collect::<Result<Vec<_>>>()?;
        let mut bodies = BTreeMap::new();
        let mut body_order = Vec::new();
        for _ in 0..r.count()? {
            let method = r.u30()?;
            let max_stack = r.u30()?;
            let locals = r.u30()?;
            let initial_scope = r.u30()?;
            let max_scope = r.u30()?;
            if method >= methods.len() || bodies.contains_key(&method) {
                return Err("Invalid or duplicate method body".into());
            }
            let code_size = r.u30()?;
            let code = r.take(code_size)?;
            let mut exceptions = Vec::new();
            for _ in 0..r.count()? {
                exceptions.push([r.u30()?, r.u30()?, r.u30()?, r.u30()?, r.u30()?]);
            }
            for &[start, end, target, _, _] in &exceptions {
                if start > end || end > code.len() || target >= code.len() {
                    return Err("Exception range is outside method body".into());
                }
            }
            bodies.insert(
                method,
                Body {
                    method,
                    max_stack,
                    locals,
                    initial_scope,
                    max_scope,
                    code,
                    exceptions,
                    traits: r.traits()?,
                },
            );
            body_order.push(method);
        }
        if r.remaining() != 0 {
            return Err(format!("Trailing ABC data at {}", r.position));
        }

        let mut index = Self {
            label,
            minor,
            major,
            ints,
            uints,
            doubles,
            strings,
            namespaces,
            namespace_sets,
            multinames,
            methods,
            metadata,
            classes,
            scripts,
            bodies,
            body_order,
            class_names: HashMap::new(),
            members: HashMap::new(),
            methods_by_name: HashMap::new(),
        };
        index.index_members()?;
        Ok(index)
    }

    fn index_members(&mut self) -> Result<()> {
        for (class, instance) in self.classes.iter().enumerate() {
            check(instance.constructor, &self.methods, "constructor")?;
            check(instance.initializer, &self.methods, "initializer")?;
            let name = self.name(instance.name)?.into_owned();
            self.class_names.entry(name).or_default().push(class);
            for (is_static, traits) in [(false, &instance.traits), (true, &instance.static_traits)]
            {
                for (trait_index, member) in traits.iter().enumerate() {
                    let name = self.name(member.name)?.into_owned();
                    let entry = Member {
                        class,
                        is_static,
                        trait_index,
                    };
                    if let (1 | 2 | 3 | 5, TraitData::Pair(_, method)) = (member.kind, &member.data)
                    {
                        check(*method, &self.methods, "trait method")?;
                        self.methods_by_name
                            .entry(name.clone())
                            .or_default()
                            .push(entry);
                    }
                    self.members.entry(name).or_default().push(entry);
                }
            }
        }
        Ok(())
    }

    pub fn name(&self, index: usize) -> Result<Cow<'a, [u8]>> {
        if index == 0 {
            return Ok(Cow::Borrowed(b"*"));
        }
        let multiname = check(index, &self.multinames, "multiname")?
            .as_ref()
            .ok_or_else(|| format!("Invalid multiname index: {index}"))?;
        match (multiname.kind, &multiname.args) {
            (7 | 13, MultinameArgs::Pair(namespace, local)) => {
                let namespace = check(*namespace, &self.namespaces, "namespace")?;
                let prefix = if let Some((_, name)) = namespace {
                    *check(*name, &self.strings, "namespace string")?
                } else {
                    &[]
                };
                let local = *check(*local, &self.strings, "name string")?;
                if prefix.is_empty() {
                    Ok(Cow::Borrowed(local))
                } else {
                    Ok(Cow::Owned([prefix, b"::", local].concat()))
                }
            }
            (9 | 14, MultinameArgs::Pair(name, _)) | (15 | 16, MultinameArgs::Single(name)) => {
                Ok(Cow::Borrowed(*check(*name, &self.strings, "name string")?))
            }
            // Do not recursively expand generic type graphs.
            (kind, _) => Ok(Cow::Owned(
                format!("<multiname:{index}:kind:{kind}>").into_bytes(),
            )),
        }
    }

    pub fn summary(&self) -> Summary {
        Summary {
            label: AbcText(self.label.to_vec()),
            version: [self.major, self.minor],
            classes: self.classes.len(),
            methods: self.methods.len(),
            bodies: self.bodies.len(),
            strings: self.strings.len() - 1,
            code_bytes: self.bodies.values().map(|body| body.code.len()).sum(),
        }
    }
}

fn check<'a, T>(index: usize, pool: &'a [T], label: &str) -> Result<&'a T> {
    pool.get(index)
        .ok_or_else(|| format!("Invalid {label} index: {index}"))
}

/// Serializes the Python parser's `surrogateescape` convention for invalid UTF-8.
#[derive(Debug, PartialEq, Eq)]
pub struct AbcText(pub Vec<u8>);

impl Serialize for AbcText {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        if let Ok(text) = std::str::from_utf8(&self.0) {
            return serializer.serialize_str(text);
        }
        use serde::ser::Error;

        let mut quoted = String::from("\"");
        for chunk in self.0.utf8_chunks() {
            let valid = serde_json::to_string(chunk.valid()).map_err(S::Error::custom)?;
            quoted.push_str(&valid[1..valid.len() - 1]);
            for byte in chunk.invalid() {
                write!(quoted, "\\udc{byte:02x}").map_err(S::Error::custom)?;
            }
        }
        quoted.push('"');
        RawValue::from_string(quoted)
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Summary {
    pub label: AbcText,
    pub version: [u16; 2],
    pub classes: usize,
    pub methods: usize,
    pub bodies: usize,
    pub strings: usize,
    pub code_bytes: usize,
}

pub fn summarize<'a>(data: &'a [u8], label: &'a [u8]) -> Result<Summary> {
    Ok(AbcIndex::parse(data, label)?.summary())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_preserve_invalid_utf8_without_colliding_with_valid_unicode() -> Result<()> {
        let mut bytes = vec![16, 0, 46, 0];
        bytes.extend([0; 12]);
        let summary = summarize(&bytes, b"a\xff\"\xef\xbf\xbd\x80")?;
        let serialized = serde_json::to_string(&summary).map_err(|error| error.to_string())?;
        assert!(serialized.contains(r#""label":"a\udcff\"�\udc80""#));
        assert_eq!(summary.version, [46, 16]);
        assert_eq!(summary.strings, 0);
        Ok(())
    }

    #[test]
    fn avm2_signed_and_unsigned_integer_limits_use_different_fifth_byte_rules() -> Result<()> {
        assert_eq!(Reader::new(&[0xff, 0xff, 0xff, 0xff, 0xff]).s32()?, -1);
        assert_eq!(
            Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x0f]).u32()?,
            u32::MAX
        );
        assert_eq!(
            Reader::new(&[0xff, 0xff, 0xff, 0xff, 0xff]).u32(),
            Err("Encoded integer exceeds 32 bits".into()),
        );
        assert_eq!(
            Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x0f]).u30(),
            Err("Index exceeds 30 bits".into()),
        );
        Ok(())
    }
}
