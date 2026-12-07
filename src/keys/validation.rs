//! Independently validates extracted bindings against declared ABC structure.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::abc::{AbcIndex, Instance, MultinameArgs, Trait, TraitData};
use crate::analysis::checked_method;
use crate::instructions::OperandValue;

#[derive(Deserialize)]
struct Contract {
    owner: String,
    kind: String,
    #[serde(rename = "type")]
    type_name: Value,
    params: Option<Vec<Value>>,
    #[serde(rename = "static")]
    static_mode: Option<bool>,
    calls: Vec<String>,
}

static CONTRACTS: LazyLock<BTreeMap<String, Contract>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("validation_contracts.json"))
        .expect("the bundled structural contracts are valid JSON")
});

struct Class<'a, 'data> {
    block: usize,
    index: &'a AbcIndex<'data>,
    instance: &'a Instance,
}

struct Declaration<'a, 'data> {
    class: &'a Class<'a, 'data>,
    static_mode: bool,
    native: &'a Trait,
}

struct Validator<'a, 'data> {
    keys: &'a IndexMap<String, String>,
    classes: IndexMap<String, Vec<Class<'a, 'data>>>,
}

fn name(index: &AbcIndex<'_>, id: usize) -> String {
    index
        .name(id)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn slot(member: &Trait) -> Option<usize> {
    match member.data {
        TraitData::Slot { type_name, .. } => Some(type_name),
        _ => None,
    }
}

impl<'a, 'data> Validator<'a, 'data> {
    fn new(blocks: &'a [AbcIndex<'data>], keys: &'a IndexMap<String, String>) -> Self {
        let mut classes: IndexMap<_, Vec<_>> = IndexMap::new();
        for (block, index) in blocks.iter().enumerate() {
            for instance in &index.classes {
                classes
                    .entry(name(index, instance.name))
                    .or_default()
                    .push(Class {
                        block,
                        index,
                        instance,
                    });
            }
        }
        Self { keys, classes }
    }

    fn resolve(&self, expected: &Value) -> Value {
        if let Some(parts) = expected.as_array() {
            Value::Array(parts.iter().map(|part| self.resolve(part)).collect())
        } else if let Some(key) = expected.as_str().and_then(|name| name.strip_prefix('$')) {
            json!(self.keys.get(key))
        } else {
            expected.clone()
        }
    }

    fn class_count(&self, name: &str) -> usize {
        self.classes.get(name).map_or(0, Vec::len)
    }

    fn owner(&self, reference: &str, seen: &mut HashSet<String>) -> Option<String> {
        if let Some(field) = reference.strip_prefix('?') {
            let field = self.keys.get(field)?;
            let mut owners = self
                .classes
                .iter()
                .filter(|(_, candidates)| {
                    candidates.iter().any(|class| {
                        class.instance.traits.iter().any(|native| {
                            slot(native).is_some() && name(class.index, native.name) == *field
                        })
                    })
                })
                .map(|(owner, _)| owner);
            let owner = owners.next()?;
            return owners.next().is_none().then(|| owner.clone());
        }
        let Some(key) = reference.strip_prefix('@') else {
            return self.keys.get(reference).cloned();
        };
        if !seen.insert(key.to_owned()) {
            return None;
        }
        let contract = CONTRACTS.get(key)?;
        let symbol = self.keys.get(key)?;
        let owner = self.owner(&contract.owner, seen)?;
        let types: HashSet<_> = self
            .declarations(&owner, symbol)
            .into_iter()
            .filter_map(|declaration| {
                slot(declaration.native).map(|id| name(declaration.class.index, id))
            })
            .collect();
        (types.len() == 1)
            .then(|| types.into_iter().next())
            .flatten()
    }

    fn declarations<'b>(&'b self, owner: &str, symbol: &str) -> Vec<Declaration<'b, 'data>> {
        let mut owner = owner.to_owned();
        let mut visited = HashSet::new();
        while visited.insert(owner.clone()) {
            let Some([class]) = self.classes.get(&owner).map(Vec::as_slice) else {
                break;
            };
            let mut owned = Vec::new();
            for (static_mode, members) in [
                (false, &class.instance.traits),
                (true, &class.instance.static_traits),
            ] {
                owned.extend(
                    members
                        .iter()
                        .filter(|native| name(class.index, native.name) == symbol)
                        .map(|native| Declaration {
                            class,
                            static_mode,
                            native,
                        }),
                );
            }
            if !owned.is_empty() {
                return owned;
            }
            owner = name(class.index, class.instance.parent);
        }
        Vec::new()
    }

    fn matches_type(&self, index: &AbcIndex<'_>, id: usize, expected: &Value) -> bool {
        if expected.is_null() {
            return true;
        }
        if let Some(expected) = expected.as_str() {
            let actual = name(index, id);
            return if expected == "@native" {
                self.class_count(&actual) == 1
            } else {
                actual == expected
            };
        }
        if let Some([family, element]) = expected.as_array().map(Vec::as_slice)
            && family == "vector"
            && let Some(Some(multiname)) = index.multinames.get(id)
            && let MultinameArgs::Generic(base, args) = &multiname.args
            && let [parameter] = args.as_slice()
        {
            return name(index, *base) == "__AS3__.vec::Vector"
                && (element == "*" || self.matches_type(index, *parameter, element));
        }
        false
    }

    fn check(&self, key: &str, symbol: &str) -> Value {
        if key.ends_with("_class_name")
            || matches!(
                key,
                "b2vec2" | "CSync_class_name" | "CheeHoleC" | "chat_class_name2"
            )
        {
            let unique = self.class_count(symbol) == 1;
            return json!({"status": status(unique), "checks": ["unique_class_declaration"],
                          "reason": if unique { "Unique class exists in this SWF" } else { "Class missing or duplicated" }});
        }
        if key == "socket_property" {
            return self.socket_property(symbol);
        }
        let Some(contract) = CONTRACTS.get(key) else {
            return json!({"status": "unverified", "checks": [], "reason": "No independent contract yet"});
        };
        let owner = self.owner(&contract.owner, &mut HashSet::new());
        let mut expected = self.resolve(&contract.type_name);
        if expected == "@self" {
            expected = json!(owner)
        }
        let params = contract.params.as_ref().map(|params| {
            params
                .iter()
                .map(|param| self.resolve(param))
                .collect::<Vec<_>>()
        });
        let Some(owner) = owner.filter(|_| {
            (contract.type_name.is_null() || !missing_type(&expected))
                && !params
                    .as_ref()
                    .is_some_and(|params| params.iter().any(missing_type))
        }) else {
            return json!({"status": "unverified", "checks": [], "reason": "Missing owner/type dependency", "owner_key": contract.owner});
        };
        if self.class_count(&owner) != 1 {
            return json!({"status": "invalid", "checks": ["owner"], "reason": "Owner class missing or duplicated", "owner_key": contract.owner});
        }
        let mut observed = Vec::new();
        let mut accepted = Vec::new();
        for declaration in self.declarations(&owner, symbol) {
            let class = declaration.class;
            let index = class.index;
            let mut row = json!({"abc": class.block, "owner": name(index, class.instance.name),
                                 "static": declaration.static_mode, "trait_kind": declaration.native.kind});
            let mode_matches = contract
                .static_mode
                .is_none_or(|expected| expected == declaration.static_mode);
            let matches = match (
                &declaration.native.data,
                contract.kind.as_str(),
                declaration.native.kind,
            ) {
                (TraitData::Slot { type_name, .. }, "field", 0 | 6) => {
                    row["type"] = json!(name(index, *type_name));
                    mode_matches && self.matches_type(index, *type_name, &expected)
                }
                (TraitData::Pair(_, id), "method", 1..=3) => {
                    let method = &index.methods[*id];
                    row["params"] = json!(
                        method
                            .params
                            .iter()
                            .map(|param| name(index, *param))
                            .collect::<Vec<_>>()
                    );
                    row["returns"] = json!(name(index, method.returns));
                    mode_matches
                        && params.as_ref().is_some_and(|params| {
                            method.params.len() == params.len()
                                && method.params.iter().zip(params).all(|(&param, expected)| {
                                    self.matches_type(index, param, expected)
                                })
                        })
                        && self.matches_type(index, method.returns, &expected)
                        && valid_method(index, *id, &contract.calls)
                }
                _ => false,
            };
            if matches {
                accepted.push(row.clone())
            }
            observed.push(row);
        }
        let unique = accepted.len() == 1;
        let declarations = if unique { accepted } else { observed };
        let mut checks = vec!["owner", "member_kind", "static_mode"];
        if contract.kind == "field" && !expected.is_null() {
            checks.push("field_type")
        }
        if contract.kind == "method" {
            checks.extend(["method_signature", "method_body"])
        }
        if !contract.calls.is_empty() {
            checks.push("native_calls")
        }
        json!({"status": status(unique), "checks": checks,
               "reason": if unique { "Independent structural contract passed" } else { "No unique declaration satisfies contract" },
               "owner_key": contract.owner, "expected": {"kind": contract.kind, "type": expected, "params": params, "static": contract.static_mode},
               "declarations": declarations})
    }

    fn socket_property(&self, symbol: &str) -> Value {
        let mut declarations = Vec::new();
        for class in self.classes.values().flatten() {
            let index = class.index;
            if name(index, class.instance.parent) != "flash.net::Socket" {
                continue;
            }
            for member in &class.instance.traits {
                if let Some(type_name) = slot(member)
                    && name(index, member.name) == symbol
                {
                    let owner = name(index, type_name);
                    if self.class_count(&owner) == 1 {
                        declarations.push(json!({"abc": class.block, "owner": name(index, class.instance.name), "type": owner, "static": false}));
                    }
                }
            }
        }
        let unique = declarations.len() == 1;
        json!({"status": status(unique), "checks": ["socket_subclass_owner", "instance_field", "declared_native_type"],
               "reason": if unique { "Unique native owner link on Socket subclass" } else { "Not a unique typed instance link on a Socket subclass" },
               "declarations": declarations})
    }
}

fn valid_method(index: &AbcIndex<'_>, id: usize, required: &[String]) -> bool {
    let Ok(code) = checked_method(index, id) else {
        return false;
    };
    if required.is_empty() {
        return true;
    }
    let calls: HashSet<_> = code
        .iter()
        .filter(|op| matches!(op.name, "callproperty" | "callpropvoid"))
        .flat_map(|op| &op.operands)
        .filter_map(|operand| {
            if let ("multiname", OperandValue::Integer(value)) = (operand.kind, &operand.value) {
                usize::try_from(*value).ok().map(|id| name(index, id))
            } else {
                None
            }
        })
        .collect();
    required.iter().all(|name| calls.contains(name))
}

fn status(unique: bool) -> &'static str {
    if unique { "validated" } else { "invalid" }
}

fn missing_type(expected: &Value) -> bool {
    expected.as_array().map_or_else(
        || expected.is_null(),
        |parts| parts.iter().any(missing_type),
    )
}

pub(super) fn validate(blocks: &[AbcIndex<'_>], keys: &IndexMap<String, String>) -> Value {
    let validator = Validator::new(blocks, keys);
    let mut results = Map::new();
    let mut counts = IndexMap::from([("validated", 0), ("unverified", 0), ("invalid", 0)]);
    for (key, symbol) in keys {
        let result = validator.check(key, symbol);
        if let Some(count) = result["status"]
            .as_str()
            .and_then(|status| counts.get_mut(status))
        {
            *count += 1
        }
        results.insert(key.clone(), result);
    }
    json!({"scope": "structural contracts; not a guarantee of runtime semantics", "summary": counts, "keys": results})
}
