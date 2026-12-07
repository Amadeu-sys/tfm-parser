//! Static operand validation, references, and control flow for AVM2 methods.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Serialize;

use crate::abc::{AbcIndex, Body};
use crate::instructions::{Instruction, OperandValue, decode};

#[derive(Serialize)]
pub struct Reference {
    method: usize,
    offset: usize,
    opcode: &'static str,
    pool: &'static str,
    index: i64,
}

#[derive(Serialize)]
pub struct BasicBlock {
    start: usize,
    end: usize,
    successors: Vec<i64>,
    exception_targets: Vec<usize>,
    invalid_targets: Vec<i64>,
}

#[derive(Default, Serialize)]
pub struct AnalysisSummary {
    decoded_methods: usize,
    total_bodies: usize,
    instructions: usize,
    references: usize,
    static_call_edges: usize,
    closure_edges: usize,
    pub complete: bool,
    control_flow_warnings: BTreeMap<usize, Vec<String>>,
    errors: BTreeMap<usize, String>,
}

pub struct Scan {
    pub summary: AnalysisSummary,
    pub references: Vec<Reference>,
}

pub struct AnalyzedCode {
    pub code: Vec<Instruction>,
    pub warnings: Vec<String>,
    pub reachable: HashSet<usize>,
}

fn terminates(name: &str) -> bool {
    matches!(
        name,
        "jump" | "lookupswitch" | "throw" | "returnvoid" | "returnvalue"
    )
}

pub fn scan_all(index: &AbcIndex<'_>, symbol: Option<&str>) -> Result<Scan, String> {
    let mut symbol_ids = HashSet::new();
    if let Some(symbol) = symbol {
        for id in 1..index.multinames.len() {
            if index.name(id)? == symbol.as_bytes() {
                symbol_ids.insert(id as i64);
            }
        }
    }
    let mut summary = AnalysisSummary {
        total_bodies: index.bodies.len(),
        ..AnalysisSummary::default()
    };
    let mut references = BTreeMap::<i64, Vec<Reference>>::new();
    for &method in &index.body_order {
        let body = &index.bodies[&method];
        let AnalyzedCode { code, warnings, .. } = match analyze_method(index, method, body) {
            Ok(result) => result,
            Err(error) => {
                summary.errors.insert(method, error);
                continue;
            }
        };
        summary.decoded_methods += 1;
        summary.instructions += code.len();
        if !warnings.is_empty() {
            summary.control_flow_warnings.insert(method, warnings);
        }
        let mut static_calls = HashSet::new();
        let mut closures = HashSet::new();
        for instruction in code {
            for operand in &instruction.operands {
                let OperandValue::Integer(value) = operand.value else {
                    continue;
                };
                match operand.kind {
                    "multiname" => {
                        if symbol_ids.contains(&value) {
                            references.entry(value).or_default().push(Reference {
                                method,
                                offset: instruction.offset,
                                opcode: instruction.name,
                                pool: operand.kind,
                                index: value,
                            });
                        }
                    }
                    "method" => match instruction.name {
                        "callstatic" => {
                            static_calls.insert(value);
                        }
                        "newfunction" => {
                            closures.insert(value);
                        }
                        _ => {}
                    },
                    "class" | "int" | "uint" | "double" | "string" | "namespace" => {}
                    _ => continue,
                }
                summary.references += 1;
            }
        }
        summary.static_call_edges += static_calls.len();
        summary.closure_edges += closures.len();
    }
    summary.complete = summary.errors.is_empty();
    Ok(Scan {
        summary,
        references: references.into_values().flatten().collect(),
    })
}

pub fn method_code(
    index: &AbcIndex<'_>,
    method: usize,
) -> Result<(Vec<Instruction>, Vec<BasicBlock>), String> {
    let body = index
        .bodies
        .get(&method)
        .ok_or_else(|| format!("Method {method} has no body"))?;
    let code = analyze_method(index, method, body)?.code;
    let blocks = basic_blocks(body, &code);
    Ok((code, blocks))
}

pub fn checked_method(index: &AbcIndex<'_>, method: usize) -> Result<Vec<Instruction>, String> {
    Ok(method_with_reachability(index, method)?.code)
}

pub fn method_with_reachability(index: &AbcIndex<'_>, method: usize) -> Result<AnalyzedCode, String> {
    let body = index
        .bodies
        .get(&method)
        .ok_or_else(|| format!("Method {method} has no body"))?;
    analyze_method(index, method, body)
}

fn analyze_method(
    index: &AbcIndex<'_>,
    method: usize,
    body: &Body<'_>,
) -> Result<AnalyzedCode, String> {
    decode_and_validate(index, body).map_err(|message| format!("Method {method}: {message}"))
}

fn decode_and_validate(
    index: &AbcIndex<'_>,
    body: &Body<'_>,
) -> Result<AnalyzedCode, String> {
    let code = decode(body.code, false)?;
    validate_operands(index, body, &code)?;
    let by_offset: HashMap<_, _> = code
        .iter()
        .map(|instruction| (instruction.offset, instruction))
        .collect();
    let length = body.code.len() as i64;
    for &[start, end, target, _, _] in &body.exceptions {
        if !by_offset.contains_key(&start)
            || (end as i64 != length && !by_offset.contains_key(&end))
            || !by_offset.contains_key(&target)
        {
            return Err("Exception boundary is inside an instruction".into());
        }
    }
    let mut reachable = HashSet::new();
    let mut pending = if code.is_empty() { Vec::new() } else { vec![0] };
    while let Some(offset) = pending.pop() {
        let Some(instruction) = usize::try_from(offset).ok().and_then(|offset| by_offset.get(&offset)) else {
            return Err(format!(
                "Reachable control flow targets non-instruction byte {offset}"
            ));
        };
        if !reachable.insert(instruction.offset) {
            continue;
        }
        pending.extend(&instruction.targets);
        if !terminates(instruction.name) {
            let next = offset + instruction.size as i64;
            if next >= length {
                return Err("Reachable code falls off the end of the method".into());
            }
            pending.push(next);
        }
        for &[start, end, target, _, _] in &body.exceptions {
            if start as i64 <= offset && offset < end as i64 {
                pending.push(target as i64);
            }
        }
    }
    let mut warnings = Vec::new();
    for instruction in &code {
        if reachable.contains(&instruction.offset) {
            continue;
        }
        for &target in &instruction.targets {
            if usize::try_from(target).ok().is_none_or(|target| !by_offset.contains_key(&target)) {
                warnings.push(format!(
                    "Unreachable {} at {} targets {target}",
                    instruction.name, instruction.offset
                ));
            }
        }
    }
    Ok(AnalyzedCode {
        code,
        warnings,
        reachable,
    })
}

fn validate_operands(
    index: &AbcIndex<'_>,
    body: &Body<'_>,
    code: &[Instruction],
) -> Result<(), String> {
    for instruction in code {
        for operand in &instruction.operands {
            let limit = match operand.kind {
                "multiname" => index.multinames.len(),
                "string" => index.strings.len(),
                "int" => index.ints.len(),
                "uint" => index.uints.len(),
                "double" => index.doubles.len(),
                "namespace" => index.namespaces.len(),
                "method" => index.methods.len(),
                "class" => index.classes.len(),
                "exception" => body.exceptions.len(),
                "local" => body.locals,
                _ => continue,
            };
            if let OperandValue::Integer(value) = operand.value
                && value >= limit as i64
            {
                let detail = if operand.kind == "local" {
                    "local register".into()
                } else {
                    format!("{} index", operand.kind)
                };
                return Err(format!(
                    "{} at byte {}: {detail} out of range",
                    instruction.name, instruction.offset
                ));
            }
        }
        if (0xd0..=0xd7).contains(&instruction.opcode)
            && usize::from(instruction.opcode & 3) >= body.locals
        {
            return Err(format!(
                "{} at byte {}: local register out of range",
                instruction.name, instruction.offset
            ));
        }
    }
    Ok(())
}

fn basic_blocks(body: &Body<'_>, code: &[Instruction]) -> Vec<BasicBlock> {
    if code.is_empty() {
        return Vec::new();
    }
    let length = body.code.len();
    let boundaries: HashSet<_> = code
        .iter()
        .map(|instruction| instruction.offset as i64)
        .collect();
    let mut leaders = BTreeSet::from([0, length]);
    for instruction in code {
        leaders.extend(
            instruction
                .targets
                .iter()
                .filter(|target| boundaries.contains(target))
                .map(|&target| target as usize),
        );
        let next = instruction.offset + instruction.size;
        if (!instruction.targets.is_empty() || terminates(instruction.name)) && next < length {
            leaders.insert(next);
        }
    }
    for &[start, end, target, _, _] in &body.exceptions {
        leaders.extend([start, end, target]);
    }
    let leaders: Vec<_> = leaders.into_iter().collect();
    let mut cursor = 0;
    let mut blocks = Vec::new();
    for range in leaders.windows(2) {
        let (start, end) = (range[0], range[1]);
        while code[cursor].offset + code[cursor].size < end {
            cursor += 1;
        }
        let last = &code[cursor];
        let (mut successors, invalid_targets): (Vec<_>, Vec<_>) = last
            .targets
            .iter()
            .copied()
            .partition(|target| boundaries.contains(target));
        if !terminates(last.name) && end < length {
            successors.push(end as i64);
        }
        let mut seen = HashSet::new();
        successors.retain(|&target| seen.insert(target));
        let exception_targets = body
            .exceptions
            .iter()
            .filter(|exception| start < exception[1] && end > exception[0])
            .map(|exception| exception[2])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        blocks.push(BasicBlock {
            start,
            end,
            successors,
            exception_targets,
            invalid_targets,
        });
        cursor += 1;
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_ABC: [u8; 16] = [16, 0, 46, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    fn method_body(code: &[u8]) -> Body<'_> {
        Body {
            method: 0,
            max_stack: 1,
            locals: 1,
            initial_scope: 0,
            max_scope: 0,
            code,
            exceptions: Vec::new(),
            traits: Vec::new(),
        }
    }

    #[test]
    fn reports_unreachable_invalid_edges_without_rejecting_the_method() -> Result<(), String> {
        let index = AbcIndex::parse(&EMPTY_ABC, b"")?;
        let body = method_body(&[0x10, 4, 0, 0, 0x10, 90, 0, 0, 0x47]);
        let AnalyzedCode { code, warnings, .. } = decode_and_validate(&index, &body)?;
        assert_eq!(warnings, ["Unreachable jump at 4 targets 98"]);
        let blocks = basic_blocks(&body, &code);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].successors, [8]);
        assert_eq!(blocks[1].invalid_targets, [98]);
        Ok(())
    }

    #[test]
    fn rejects_reachable_invalid_edges_and_invalid_local_registers() -> Result<(), String> {
        let index = AbcIndex::parse(&EMPTY_ABC, b"")?;
        let jump = method_body(&[0x10, 90, 0, 0, 0x47]);
        let local = method_body(&[0xd1, 0x47]);
        assert_eq!(
            decode_and_validate(&index, &jump).err().as_deref(),
            Some("Reachable control flow targets non-instruction byte 94")
        );
        assert_eq!(
            decode_and_validate(&index, &local).err().as_deref(),
            Some("getlocal_1 at byte 0: local register out of range")
        );
        Ok(())
    }
}
