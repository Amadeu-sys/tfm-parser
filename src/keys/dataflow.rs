//! Local and stack provenance over the reachable AVM2 control-flow graph.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use indexmap::IndexMap;
use num_bigint::BigInt;

use super::casting::controller_fields;
use super::components::unique_class;
use super::constants::{Constant, Constants, instruction_literal, numeric_type};
use super::families::local_register;
use super::widgets::all_methods;
use super::{Extractor, RuleResult, arg};
use crate::abc::{AbcIndex, Instance};
use crate::analysis::checked_method;
use crate::instructions::Instruction;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Literal {
    Bool(bool),
    Int(BigInt),
    Float(u64),
    String(Vec<u8>),
}

impl Literal {
    fn from_constant(value: Constant) -> Option<Self> {
        Some(match value {
            Constant::Bool(value) => Self::Bool(value),
            Constant::Int(value) => Self::Int(value),
            Constant::Float(value) => Self::Float(if value == 0.0 { 0 } else { value.to_bits() }),
            Constant::Bytes(value) => Self::String(value),
            _ => return None,
        })
    }

    fn to_constant(&self) -> Constant {
        match self {
            Self::Bool(value) => Constant::Bool(*value),
            Self::Int(value) => Constant::Int(value.clone()),
            Self::Float(bits) => Constant::Float(f64::from_bits(*bits)),
            Self::String(bytes) => Constant::Bytes(bytes.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Expr {
    Unknown,
    Literal(Literal),
    This(String),
    Argument(usize),
    Class(Option<String>),
    Scope(Option<String>),
    Read(Value, String),
    Unary(&'static str, Value),
    Binary(&'static str, Value, Value),
    Call(Value, Option<String>, Vec<Value>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Value(Rc<Expr>, u8);

impl Value {
    pub fn unknown() -> Self {
        Self(Rc::new(Expr::Unknown), 0)
    }

    pub fn new(expr: Expr) -> Self {
        let depth = match &expr {
            Expr::Unknown => return Self::unknown(),
            Expr::Read(value, _) | Expr::Unary(_, value) => Self::known_depth(value),
            Expr::Binary(_, left, right) => Self::known_depth(left)
                .zip(Self::known_depth(right))
                .map(|(left, right)| left.max(right)),
            // The original treats the tuple of call arguments as one opaque value
            // for depth accounting, while still retaining it for provenance.
            Expr::Call(receiver, _, _) => Self::known_depth(receiver),
            _ => Some(0),
        };
        match depth {
            Some(depth) if depth < 20 => Self(Rc::new(expr), depth + 1),
            _ => Self::unknown(),
        }
    }

    fn known_depth(value: &Self) -> Option<u8> {
        (!value.is_unknown()).then_some(value.1)
    }

    pub fn class(name: String) -> Self {
        Self::new(Expr::Class(Some(name)))
    }
    pub fn this(name: String) -> Self {
        Self::new(Expr::This(name))
    }
    pub fn argument(index: usize) -> Self {
        Self::new(Expr::Argument(index))
    }
    pub fn read(receiver: Self, name: String) -> Self {
        Self::new(Expr::Read(receiver, name))
    }
    pub fn expr(&self) -> &Expr {
        &self.0
    }
    pub fn is_unknown(&self) -> bool {
        matches!(self.expr(), Expr::Unknown)
    }

    fn literal(constant: Constant) -> Self {
        Literal::from_constant(constant)
            .map_or_else(Self::unknown, |value| Self::new(Expr::Literal(value)))
    }
}

fn binary(op: &'static str, left: Value, right: Value) -> Value {
    if matches!(op, "add" | "add_i") {
        if let Expr::Unary("negate" | "negate_i", inner) = left.expr() {
            return Value::new(Expr::Binary("subtract", right, inner.clone()));
        }
        if let Expr::Unary("negate" | "negate_i", inner) = right.expr() {
            return Value::new(Expr::Binary("subtract", left, inner.clone()));
        }
    }
    Value::new(Expr::Binary(
        match op {
            "add_i" => "add",
            "subtract_i" => "subtract",
            "multiply_i" => "multiply",
            "strictequals" => "equals",
            other => other,
        },
        left,
        right,
    ))
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    stack: Vec<Value>,
    locals: Vec<Value>,
    facts: HashSet<Value>,
}

type Edges = Vec<(i64, State)>;

#[derive(Debug)]
pub struct Write {
    pub receiver: Value,
    pub member: Option<String>,
    pub value: Value,
    pub offset: usize,
}

#[derive(Debug)]
pub struct Call {
    pub receiver: Value,
    pub member: Option<String>,
    pub args: Vec<Value>,
    pub facts: HashSet<Value>,
    pub offset: usize,
}

#[derive(Debug)]
pub struct Read {
    pub receiver: Value,
    pub member: Option<String>,
    pub offset: usize,
}

enum Event {
    Write(Write),
    Call(Call),
    Return(Value),
    Read(Read),
}

#[derive(Default)]
pub struct FlowReport {
    pub complete: bool,
    pub writes: Vec<Write>,
    pub calls: Vec<Call>,
    pub returns: Vec<Value>,
    pub reads: Vec<Read>,
    pub error: Option<String>,
    pub steps: usize,
}

pub struct Flow<'index, 'data> {
    constants: Constants<'index, 'data>,
    pub cache: IndexMap<(String, usize), Rc<FlowReport>>,
    identities: HashMap<(String, String), bool>,
    fields: HashMap<(String, String), Constant>,
}

impl<'index, 'data> Flow<'index, 'data> {
    pub fn new(index: &'index AbcIndex<'data>) -> Self {
        Self {
            constants: Constants::new(index),
            cache: IndexMap::new(),
            identities: HashMap::new(),
            fields: HashMap::new(),
        }
    }

    pub fn constant(&mut self, e: &Extractor<'_, '_>, node: &Value) -> RuleResult<Constant> {
        match node.expr() {
            Expr::Literal(value) => Ok(value.to_constant()),
            Expr::Read(receiver, field) => {
                let Expr::Class(Some(owner)) = receiver.expr() else {
                    return Ok(Constant::Unknown);
                };
                let key = (owner.clone(), field.clone());
                if let Some(value) = self.fields.get(&key) {
                    return Ok(value.clone());
                }
                self.fields.insert(key.clone(), Constant::Unknown);
                let mut result = self.constants.field(owner, field);
                if result == Constant::Unknown
                    && let Some(cls) = unique_class(e, owner.as_str())
                    && let Some(fallback) = self.constructor_constant(e, cls, field)?
                {
                    result = fallback;
                }
                self.fields.insert(key, result.clone());
                Ok(result)
            }
            _ => Ok(Constant::Unknown),
        }
    }

    fn constructor_constant(
        &mut self,
        e: &Extractor<'_, '_>,
        cls: &Instance,
        field: &str,
    ) -> RuleResult<Option<Constant>> {
        let mut found = Vec::new();
        for mid in [cls.initializer, cls.constructor] {
            if !e.index.bodies.contains_key(&mid) {
                continue;
            }
            let code = e.code(mid)?;
            for (i, op) in code.iter().enumerate() {
                if !matches!(op.name, "initproperty" | "setproperty")
                    || e.member(op)?.as_deref() != Some(field)
                {
                    continue;
                }
                for start in (i.saturating_sub(39)..i).rev() {
                    let begin = &code[start];
                    if begin.name == "getlocal_0"
                        || (matches!(begin.name, "findproperty" | "findpropstrict")
                            && e.member(begin)?.as_deref() == Some(field))
                    {
                        found.push(self.constants.expression(cls, &code[start + 1..i]));
                        break;
                    }
                }
            }
        }
        Ok(found
            .first()
            .filter(|first| found.iter().all(|item| item.numeric_eq(first)))
            .cloned())
    }

    fn identity(&mut self, e: &Extractor<'_, '_>, owner: &str, name: &str) -> RuleResult<bool> {
        let key = (owner.to_owned(), name.to_owned());
        if let Some(value) = self.identities.get(&key) {
            return Ok(*value);
        }
        let mut candidates = 0;
        let class_ids = e
            .index
            .class_names
            .get(owner.as_bytes())
            .into_iter()
            .flatten();
        for &id in class_ids {
            let cls = &e.index.classes[id];
            for (mid, candidate, method) in all_methods(e, cls)? {
                if candidate != name
                    || method.params.len() != 1
                    || !e.index.bodies.contains_key(&mid)
                {
                    continue;
                }
                let code = e.code(mid)?;
                if code.len() > 80 || code.iter().any(|op| op.name.starts_with("call")) {
                    continue;
                }
                let summary = self.analyze(e, cls, mid);
                if summary.complete
                    && summary.writes.is_empty()
                    && summary.calls.is_empty()
                    && !summary.returns.is_empty()
                    && summary
                        .returns
                        .iter()
                        .all(|value| *value == Value::argument(1))
                {
                    candidates += 1;
                }
            }
        }
        self.identities.insert(key, candidates == 1);
        Ok(candidates == 1)
    }

    pub fn analyze(&mut self, e: &Extractor<'_, '_>, cls: &Instance, mid: usize) -> Rc<FlowReport> {
        let owner = match e.name(cls.name) {
            Ok(owner) => owner,
            Err(error) => {
                return Rc::new(FlowReport {
                    error: Some(error),
                    ..FlowReport::default()
                });
            }
        };
        let key = (owner.clone(), mid);
        if let Some(report) = self.cache.get(&key) {
            return report.clone();
        }
        self.cache.insert(
            key.clone(),
            Rc::new(FlowReport {
                error: Some("analysis pending".into()),
                ..FlowReport::default()
            }),
        );
        let result = self
            .analyze_method(e, mid, owner)
            .unwrap_or_else(|error| FlowReport {
                error: Some(error),
                ..FlowReport::default()
            });
        let result = Rc::new(result);
        self.cache.insert(key, result.clone());
        result
    }

    fn analyze_method(
        &mut self,
        e: &Extractor<'_, '_>,
        mid: usize,
        owner: String,
    ) -> RuleResult<FlowReport> {
        let body = e.index.bodies.get(&mid).ok_or_else(|| mid.to_string())?;
        if !body.exceptions.is_empty() {
            return Err("Dataflow exception handlers not supported yet".into());
        }
        let code = checked_method(e.index, mid)?;
        let by_offset: HashMap<_, _> = code.iter().map(|op| (op.offset, op)).collect();
        let method = &e.index.methods[mid];
        if body.locals > 4096 || code.len() > 30_000 {
            return Err("Dataflow method limit".into());
        }
        if body.locals <= method.params.len() {
            return Err("Invalid dataflow local count".into());
        }
        let mut locals = vec![Value::unknown(); body.locals];
        locals[0] = Value::this(owner);
        for (id, slot) in locals
            .iter_mut()
            .enumerate()
            .skip(1)
            .take(method.params.len())
        {
            *slot = Value::argument(id);
        }
        let mut states = BTreeMap::from([(
            0,
            State {
                stack: Vec::new(),
                locals,
                facts: HashSet::new(),
            },
        )]);
        let mut queue = VecDeque::from([0]);
        let mut pending = HashSet::from([0]);
        let mut steps = 0;
        while let Some(offset) = queue.pop_front() {
            pending.remove(&offset);
            steps += 1;
            if steps > 100_000 {
                return Err("Dataflow convergence limit".into());
            }
            let op = by_offset.get(&offset).ok_or_else(|| offset.to_string())?;
            let (_, edges) = self.step(e, op, states[&offset].clone(), mid)?;
            for (destination, incoming) in edges {
                let destination = usize::try_from(destination)
                    .ok()
                    .filter(|d| by_offset.contains_key(d))
                    .ok_or_else(|| "Invalid dataflow edge".to_owned())?;
                let merged = states
                    .get(&destination)
                    .map_or_else(|| Ok(incoming.clone()), |old| merge(old, &incoming))?;
                if states.get(&destination) != Some(&merged) {
                    states.insert(destination, merged);
                    if pending.insert(destination) {
                        queue.push_back(destination);
                    }
                }
            }
        }
        let mut report = FlowReport {
            complete: true,
            steps,
            ..FlowReport::default()
        };
        for (offset, state) in states {
            let (events, _) = self.step(e, by_offset[&offset], state, mid)?;
            for event in events {
                match event {
                    Event::Write(write) => report.writes.push(write),
                    Event::Read(read) => report.reads.push(read),
                    Event::Call(call) => report.calls.push(call),
                    Event::Return(value) => report.returns.push(value),
                }
            }
        }
        Ok(report)
    }

    fn call(
        &mut self,
        e: &Extractor<'_, '_>,
        call: Call,
        events: &mut Vec<Event>,
    ) -> RuleResult<Value> {
        let result = if let (Expr::Class(Some(owner)), Some(member), [argument]) = (
            call.receiver.expr(),
            call.member.as_deref(),
            call.args.as_slice(),
        ) && !member.is_empty()
            && self.identity(e, owner, member)?
        {
            argument.clone()
        } else {
            Value::new(Expr::Call(
                call.receiver.clone(),
                call.member.clone(),
                call.args.clone(),
            ))
        };
        events.push(Event::Call(call));
        Ok(result)
    }

    fn numeric_conversion(
        &self,
        e: &Extractor<'_, '_>,
        mid: usize,
        name: &'static str,
        value: Value,
    ) -> RuleResult<Value> {
        let target = numeric_type(name);
        let source = match value.expr() {
            Expr::Argument(id) => Some(e.name(e.index.methods[mid].params[id - 1])?),
            Expr::Read(receiver, name) => match receiver.expr() {
                Expr::This(owner) | Expr::Class(Some(owner)) => {
                    match unique_class(e, owner.as_str()) {
                        Some(cls) => controller_fields(e, cls)?
                            .get(name)
                            .map(|(_, kind)| kind.clone()),
                        None => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        if source.as_deref() == Some(target) {
            return Ok(value);
        }
        if let Expr::Literal(literal) = value.expr() {
            let converted = Constants::cast(target, &literal.to_constant());
            if converted != Constant::Unknown {
                return Ok(Value::literal(converted));
            }
        }
        Ok(Value::new(Expr::Unary(name, value)))
    }

    fn step(
        &mut self,
        e: &Extractor<'_, '_>,
        op: &Instruction,
        mut state: State,
        mid: usize,
    ) -> RuleResult<(Vec<Event>, Edges)> {
        let mut events = Vec::new();
        let stack = &mut state.stack;
        match op.name {
            name if name.starts_with("getlocal") || name.starts_with("setlocal") => {
                let index =
                    local_register(op).ok_or_else(|| "Invalid local register".to_owned())?;
                if name.starts_with("get") {
                    stack.push(state.locals[index].clone());
                } else {
                    state.locals[index] = pop(stack)?;
                }
            }
            "kill" | "inclocal" | "inclocal_i" | "declocal" | "declocal_i" => {
                state.locals[arg(op, 0)?] = Value::unknown()
            }
            "hasnext2" => {
                for position in 0..op.operands.len() {
                    state.locals[arg(op, position)?] = Value::unknown();
                }
                stack.push(Value::unknown());
            }
            "nextvalue" | "nextname" | "hasnext" => {
                pop(stack)?;
                pop(stack)?;
                stack.push(Value::unknown());
            }
            "debug" | "debugline" | "debugfile" | "bkptline" | "bkpt" | "timestamp" | "nop"
            | "label" | "popscope" => {}
            "pushscope" | "pushwith" | "pop" => {
                pop(stack)?;
            }
            "dup" => {
                let value = pop(stack)?;
                stack.extend([value.clone(), value]);
            }
            "swap" => {
                let right = pop(stack)?;
                let left = pop(stack)?;
                stack.extend([right, left]);
            }
            "pushbyte" | "pushshort" | "pushint" | "pushuint" | "pushdouble" | "pushstring"
            | "pushtrue" | "pushfalse" => {
                let value = instruction_literal(e.index, op)
                    .ok_or_else(|| "Invalid constant pool index".to_owned())?;
                stack.push(Value::literal(value));
            }
            "pushnull" | "pushundefined" | "pushnan" | "getglobalscope" | "getscopeobject"
            | "getouterscope" => stack.push(Value::unknown()),
            "getlex" => stack.push(Value::new(Expr::Class(e.member(op)?))),
            "findproperty" | "findpropstrict" => {
                property_name(e, stack, op)?;
                stack.push(Value::new(Expr::Scope(e.member(op)?)));
            }
            "getproperty" | "getsuper" => {
                let member = property_name(e, stack, op)?;
                let receiver = pop(stack)?;
                let value = member
                    .as_ref()
                    .filter(|value| !value.is_empty())
                    .map_or_else(Value::unknown, |name| {
                        Value::read(receiver.clone(), name.clone())
                    });
                events.push(Event::Read(Read {
                    receiver,
                    member,
                    offset: op.offset,
                }));
                stack.push(value);
            }
            "setproperty" | "initproperty" | "setsuper" => {
                let value = pop(stack)?;
                let member = property_name(e, stack, op)?;
                let receiver = pop(stack)?;
                events.push(Event::Write(Write {
                    receiver,
                    member,
                    value,
                    offset: op.offset,
                }));
            }
            name @ ("convert_d" | "convert_i" | "convert_u" | "coerce_d" | "coerce_i"
            | "coerce_u") => {
                let value = pop(stack)?;
                stack.push(self.numeric_conversion(e, mid, name, value)?);
            }
            "coerce" | "coerce_a" | "convert_o" | "coerce_o" => {}
            "convert_b" | "coerce_b" => {
                let value = pop(stack)?;
                stack.push(Value::new(Expr::Unary("truth", value)));
            }
            "convert_s" | "coerce_s" => {
                pop(stack)?;
                stack.push(Value::unknown());
            }
            name @ ("negate" | "negate_i" | "not" | "bitnot" | "increment" | "increment_i"
            | "decrement" | "decrement_i" | "typeof") => {
                let value = pop(stack)?;
                stack.push(Value::new(Expr::Unary(name, value)));
            }
            name @ ("add" | "add_i" | "subtract" | "subtract_i" | "multiply" | "multiply_i"
            | "divide" | "modulo" | "equals" | "strictequals" | "lessthan"
            | "lessequals" | "greaterthan" | "greaterequals" | "bitand" | "bitor"
            | "bitxor" | "lshift" | "rshift" | "urshift") => {
                let right = pop(stack)?;
                let left = pop(stack)?;
                stack.push(binary(name, left, right));
            }
            "callproperty" | "callpropvoid" | "callproplex" | "callsuper" | "callsupervoid"
            | "constructprop" => {
                let args = arguments(stack, op)?;
                let member = property_name(e, stack, op)?;
                let receiver = pop(stack)?;
                let result = self.call(
                    e,
                    Call {
                        offset: op.offset,
                        facts: state.facts.clone(),
                        receiver,
                        member,
                        args,
                    },
                    &mut events,
                )?;
                if !matches!(op.name, "callpropvoid" | "callsupervoid") {
                    stack.push(result);
                }
            }
            "constructsuper" => {
                arguments(stack, op)?;
                pop(stack)?;
            }
            "call" | "construct" | "callstatic" | "callmethod" => {
                let args = arguments(stack, op)?;
                let receiver = pop(stack)?;
                if op.name == "call" {
                    pop(stack)?;
                }
                stack.push(self.call(
                    e,
                    Call {
                        offset: op.offset,
                        facts: state.facts.clone(),
                        receiver,
                        member: None,
                        args,
                    },
                    &mut events,
                )?);
            }
            "returnvalue" | "returnvoid" | "throw" => {
                if op.name == "returnvalue" {
                    events.push(Event::Return(pop(stack)?));
                }
                if op.name == "throw" {
                    pop(stack)?;
                }
                return Ok((events, vec![]));
            }
            "lookupswitch" => {
                pop(stack)?;
                return Ok((
                    events,
                    op.targets
                        .iter()
                        .map(|&target| (target, state.clone()))
                        .collect(),
                ));
            }
            "jump" => return Ok((events, vec![(op.targets[0], state)])),
            name if name.starts_with("if") => {
                let condition = branch_condition(name, stack)?;
                let opposite = match condition.expr() {
                    Expr::Unary("not", value) => value.clone(),
                    _ => Value::new(Expr::Unary("not", condition.clone())),
                };
                let mut taken = state.clone();
                add_fact(&mut taken, condition);
                add_fact(&mut state, opposite);
                return Ok((
                    events,
                    vec![
                        (op.targets[0], taken),
                        ((op.offset + op.size) as i64, state),
                    ],
                ));
            }
            name => return Err(format!("Unsupported dataflow instruction: {name}")),
        }
        if stack.len() > 4096 {
            return Err("Dataflow stack limit".into());
        }
        Ok((events, vec![((op.offset + op.size) as i64, state)]))
    }
}

fn merge(left: &State, right: &State) -> RuleResult<State> {
    if left.stack.len() != right.stack.len() {
        return Err("Dataflow stack depth mismatch at join".into());
    }
    let values = |left: &[Value], right: &[Value]| {
        left.iter()
            .zip(right)
            .map(|(a, b)| if a == b { a.clone() } else { Value::unknown() })
            .collect()
    };
    Ok(State {
        stack: values(&left.stack, &right.stack),
        locals: values(&left.locals, &right.locals),
        facts: left.facts.intersection(&right.facts).cloned().collect(),
    })
}

fn pop(stack: &mut Vec<Value>) -> RuleResult<Value> {
    stack
        .pop()
        .ok_or_else(|| "Dataflow stack underflow".to_owned())
}

fn arguments(stack: &mut Vec<Value>, op: &Instruction) -> RuleResult<Vec<Value>> {
    let count = arg(op, op.operands.len() - 1)?;
    let start = stack
        .len()
        .checked_sub(count)
        .ok_or_else(|| "Dataflow stack underflow".to_owned())?;
    Ok(stack.split_off(start))
}

fn property_name(
    e: &Extractor<'_, '_>,
    stack: &mut Vec<Value>,
    op: &Instruction,
) -> RuleResult<Option<String>> {
    let position = op
        .operands
        .iter()
        .position(|operand| operand.kind == "multiname")
        .ok_or_else(|| "Invalid multiname operand".to_owned())?;
    let index = arg(op, position)?;
    let Some(name) = e.index.multinames.get(index).and_then(Option::as_ref) else {
        return Err("'NoneType' object is not subscriptable".into());
    };
    match name.kind {
        15 | 16 | 27 | 28 => {
            pop(stack)?;
            Ok(None)
        }
        17 | 18 => {
            pop(stack)?;
            pop(stack)?;
            Ok(None)
        }
        _ => e.member(op),
    }
}

fn branch_condition(name: &'static str, stack: &mut Vec<Value>) -> RuleResult<Value> {
    let right = pop(stack)?;
    if matches!(name, "iftrue" | "iffalse") {
        let condition = match right.expr() {
            Expr::Unary("truth", value) => value.clone(),
            _ => right,
        };
        return Ok(if name == "iffalse" {
            Value::new(Expr::Unary("not", condition))
        } else {
            condition
        });
    }
    let left = pop(stack)?;
    let op = if matches!(name, "ifeq" | "ifne" | "ifstricteq" | "ifstrictne") {
        "equals"
    } else {
        name
    };
    let condition = binary(op, left, right);
    Ok(if matches!(name, "ifne" | "ifstrictne") {
        Value::new(Expr::Unary("not", condition))
    } else {
        condition
    })
}

fn add_fact(state: &mut State, fact: Value) {
    if !fact.is_unknown() && state.facts.len() < 16 {
        state.facts.insert(fact);
    }
}
