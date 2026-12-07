//! Native key rules over indexed ABC structures. Reference files never enter these rules.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Value, json};

use crate::abc::{AbcIndex, Instance, Method, Trait, TraitData};
use crate::analysis::checked_method;
use crate::instructions::{Instruction, OperandValue};

mod physics;
mod components;
mod constants;
mod casting;
mod collections;
mod compatibility;
mod descriptors;
pub mod dataflow;
mod families;
mod flow_rules;
mod mechanics;
mod motion_bindings;
mod packet_types;
mod player_details;
mod resources;
mod runtime_metadata;
mod runtime_views;
mod transports;
pub mod validation;
mod widgets;
mod world_objects;

pub type RuleResult<T = ()> = Result<T, String>;
type Code = Rc<[Instruction]>;

#[derive(Clone, Serialize)]
struct Evidence {
    abc: usize,
    class: String,
    method: usize,
    offsets: Vec<usize>,
    reason: String,
}

#[derive(Default)]
pub struct Candidates {
    values: IndexMap<String, IndexMap<String, Vec<Evidence>>>,
    errors: IndexMap<String, String>,
    pub flow: Vec<Value>,
}

impl Candidates {
    pub fn unique(&self, key: &str) -> Option<String> {
        let values = self.values.get(key)?;
        if values.len() == 1 {
            values.first().map(|(value, _)| value.clone())
        } else {
            None
        }
    }
}

pub struct Extractor<'a, 'data> {
    pub index: &'a AbcIndex<'data>,
    pub block: usize,
    pub result: &'a mut Candidates,
    normalized: RefCell<HashMap<usize, RuleResult<Code>>>,
}

impl<'a, 'data> Extractor<'a, 'data> {
    pub fn new(index: &'a AbcIndex<'data>, block: usize, result: &'a mut Candidates) -> Self {
        Self { index, block, result, normalized: RefCell::new(HashMap::new()) }
    }

    pub fn name(&self, index: usize) -> RuleResult<String> {
        String::from_utf8(self.index.name(index)?.into_owned())
            .map_err(|_| format!("Invalid UTF-8 in multiname {index}"))
    }

    pub fn code(&self, method: usize) -> RuleResult<Code> {
        self.normalized.borrow_mut().entry(method).or_insert_with(|| {
            let mut code = checked_method(self.index, method)?;
            code.retain(|op| !matches!(op.name, "debug" | "debugline" | "debugfile" | "bkptline" | "bkpt" | "timestamp" | "nop" | "label"));
            Ok(code.into())
        }).clone()
    }

    pub fn member(&self, op: &Instruction) -> RuleResult<Option<String>> {
        op.operands.iter().position(|operand| operand.kind == "multiname")
            .map(|position| self.name(arg(op, position)?)).transpose()
    }

    pub fn fields<'class>(&self, class: &'class Instance) -> RuleResult<IndexMap<String, (&'class Trait, String)>> {
        class.traits.iter().filter(|entry| matches!(entry.kind, 0 | 6))
            .map(|entry| Ok((self.name(entry.name)?, (entry, self.name(slot_type(entry)?)?)))).collect()
    }

    pub fn methods(&self, class: &Instance) -> RuleResult<Vec<(usize, String, &'a Method)>> {
        class.traits.iter().filter(|entry| matches!(entry.kind, 1..=3)).map(|entry| {
            let id = method_id(entry)?;
            Ok((id, self.name(entry.name)?, &self.index.methods[id]))
        }).collect()
    }

    pub fn params(&self, method: &Method) -> RuleResult<Vec<String>> {
        method.params.iter().map(|&id| self.name(id)).collect()
    }

    pub fn unique(&self, key: &str) -> Option<String> {
        self.result.unique(key)
    }

    pub fn emit(&mut self, key: &str, value: impl Into<String>, class: &Instance, method: usize, reason: &str, offsets: &[usize]) -> RuleResult {
        let class = self.name(class.name)?;
        self.result.values.entry(key.to_owned()).or_default().entry(value.into()).or_default().push(Evidence {
            abc: self.block,
            class,
            method,
            offsets: offsets.to_vec(),
            reason: reason.to_owned(),
        });
        Ok(())
    }

    fn rule(&mut self, name: &str, runner: impl FnOnce(&mut Self) -> RuleResult) {
        if let Err(error) = runner(self) {
            self.result.errors.insert(format!("abc{}:{name}", self.block), error);
        }
    }

    fn run(&mut self) {
        self.rule("physics", physics::physics);
        self.rule("log_windows", physics::log_windows);
        self.rule("interface", physics::interface_methods);
        self.rule("native_ui", families::interface);
        self.rule("scene", families::scene);
        self.rule("movement_gates", families::gates);
        self.rule("local_player", families::local_player);
        self.rule("movement_packet", families::movement_packet);
        self.rule("chat", families::chat);
        self.rule("physics_geometry", families::physics_geometry);
        self.rule("hole_lists", families::hole_lists);
        self.rule("collisions", components::collisions);
        self.rule("appearance", components::appearance);
        self.rule("chat_channels", components::chat_channels);
        self.rule("physical_scalars", mechanics::physical_scalars);
        self.rule("native_inputs", components::native_inputs);
        self.rule("widget_factories", widgets::widget_factories);
        self.rule("widget_text", widgets::widget_text);
        self.rule("preparation_layers", widgets::preparation_layers);
        self.rule("resource_domains", resources::resource_domains);
        self.rule("player_details", player_details::player_details);
        self.rule("packet_types", packet_types::packet_types);
        self.rule("casting", casting::casting);
        self.rule("transports", transports::transports);
        self.rule("runtime_views", runtime_views::runtime_views);
        self.rule("motion_bindings", motion_bindings::motion_bindings);
        self.rule("runtime_metadata", runtime_metadata::runtime_metadata);
        self.rule("collections", collections::collections);
        self.rule("world_objects", world_objects::world_objects);
        self.rule("descriptors", descriptors::descriptors);
        self.rule("compatibility", compatibility::compatibility);
        self.rule("dataflow", flow_rules::flow_rules);
    }
}

pub fn integer(op: &Instruction, position: usize) -> RuleResult<i64> {
    match op.operands.get(position).map(|operand| &operand.value) {
        Some(OperandValue::Integer(value)) => Ok(*value),
        _ => Err(format!("{} at byte {}: missing integer operand {position}", op.name, op.offset)),
    }
}

pub fn arg(op: &Instruction, position: usize) -> RuleResult<usize> {
    usize::try_from(integer(op, position)?).map_err(|_| format!("{} at byte {}: negative index", op.name, op.offset))
}

pub fn slot_type(entry: &Trait) -> RuleResult<usize> {
    match entry.data {
        TraitData::Slot { type_name, .. } => Ok(type_name),
        TraitData::Pair(..) => Err("Expected a slot trait".into()),
    }
}

pub fn method_id(entry: &Trait) -> RuleResult<usize> {
    match entry.data {
        TraitData::Pair(_, id) => Ok(id),
        TraitData::Slot { .. } => Err("Expected a method trait".into()),
    }
}

#[derive(serde::Deserialize)]
struct Schema {
    keys: BTreeSet<String>,
}

static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
    serde_json::from_str(include_str!("schema.json")).expect("embedded key schema is valid")
});

pub fn extract(blocks: &[AbcIndex<'_>]) -> Value {
    let mut candidates = Candidates::default();
    for (number, index) in blocks.iter().enumerate() {
        Extractor::new(index, number, &mut candidates).run();
    }
    let mut keys = IndexMap::new();
    let mut evidence = IndexMap::new();
    let mut ambiguous = IndexMap::new();
    for (key, values) in candidates.values {
        if values.len() == 1 {
            if let Some((value, records)) = values.into_iter().next() {
                keys.insert(key.clone(), value);
                evidence.insert(key, records);
            }
        } else {
            ambiguous.insert(key, values.into_iter().map(|(value, evidence)| json!({"value": value, "evidence": evidence})).collect::<Vec<_>>());
        }
    }
    let found: BTreeSet<_> = keys.keys().cloned().collect();
    let missing: Vec<_> = SCHEMA.keys.difference(&found).collect();
    let mut validation = validation::validate(blocks, &keys);
    validation["summary"]["missing"] = json!(missing.len());
    json!({
        "keys": keys,
        "ambiguous": ambiguous,
        "evidence": evidence,
        "rule_errors": candidates.errors,
        "dataflow": candidates.flow,
        "validation": validation,
        "coverage": {"expected": SCHEMA.keys.len(), "extracted": SCHEMA.keys.len() - missing.len(),
            "missing": missing, "unexpected": found.difference(&SCHEMA.keys).collect::<Vec<_>>()},
    })
}
