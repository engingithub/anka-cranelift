//! Native Anka scalar selection from verified CLIF, independent of Rust item names.
use crate::ir::{Function, InstructionData as D, Opcode as O, Value, condcodes::IntCC, types};
use alloc::{collections::BTreeMap, string::String, vec::Vec};

/// Source of the result on one path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// Incoming scalar lane.
    Lane(u8),
    /// CLIF integer constant.
    Literal(i64),
    /// A scalar operation on a previously computed value.
    Derived(usize),
}

/// Operations on one scalar result, ordered from input to output.
#[derive(Debug)]
pub enum Op {
    /// Normalize to the low bits, optionally sign extending.
    Extend(u32, bool),
    /// Rotate within the indicated width by a lane or constant.
    Rotate(u32, Word, bool),
}

/// A leaf with at most one data-dependent zero test.
#[derive(Debug)]
pub struct Choice {
    /// The input lane compared to zero, if any.
    pub lane: Option<u8>,
    /// Result when the input is zero.
    pub zero: Word,
    /// Result when the input is nonzero.
    pub nonzero: Word,
    /// Each derived value references an earlier value and one operation.
    pub ops: Vec<(Word, Op)>,
}

// Evaluate only control and scalar copies. Keep all caller values symbolic.
// A path can fold the discriminant of an Option without ever reading a host
// allocation. Both possible outcomes must lower before any AOM is emitted.
fn path(f: &Function, zero: bool, ops: &mut Vec<(Word, Op)>) -> Result<(Option<u8>, Word), String> {
    let d = &f.dfg;
    let mut block = f.layout.entry_block().ok_or("no entry")?;
    let mut values = BTreeMap::new();
    let mut slots = BTreeMap::new();
    let mut seen = Vec::new();
    let mut test = None;
    for (i, &v) in d.block_params(block).iter().enumerate() {
        values.insert(v, Word::Lane(i as u8));
    }
    let mut is_zero = |w: Word| -> Result<bool, String> {
        match w {
            Word::Literal(n) => Ok(n == 0),
            Word::Derived(_) => return Err("computed scalar predicate".into()),
            Word::Lane(r) => {
                if test.replace(r).is_some_and(|old| old != r) {
                    return Err("multiple predicates".into());
                }
                Ok(zero)
            }
        }
    };
    'cfg: loop {
        if seen.contains(&block) {
            return Err("loop in scalar leaf".into());
        }
        seen.push(block);
        for i in f.layout.block_insts(block) {
            let get = |v: Value| {
                values
                    .get(&d.resolve_aliases(v))
                    .copied()
                    .ok_or("unknown scalar")
            };
            let ty = || d.value_type(d.first_result(i));
            let value = match d.insts[i] {
                D::NullAry { opcode: O::Nop } => continue,
                D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                } if integer(ty()) => {
                    Word::Literal(imm.bits() << (64 - ty().bits()) >> (64 - ty().bits()))
                }
                D::StackStore {
                    opcode: O::StackStore,
                    arg,
                    stack_slot,
                    offset,
                } if d.value_type(arg) == types::I64 && i32::from(offset) == 0 => {
                    slots.insert(stack_slot, get(arg)?);
                    continue;
                }
                D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } if ty() == types::I64 && i32::from(offset) == 0 => {
                    *slots.get(&stack_slot).ok_or("uninitialized scalar slot")?
                }
                D::IntCompareImm {
                    opcode: O::IcmpImm,
                    cond,
                    arg,
                    imm,
                } if d.value_type(arg) == types::I64 => {
                    let result = match (cond, get(arg)?) {
                        (IntCC::Equal, v) if imm.bits() == 0 => is_zero(v)?,
                        (IntCC::NotEqual, v) if imm.bits() == 0 => !is_zero(v)?,
                        (IntCC::UnsignedGreaterThan, Word::Literal(n)) => {
                            (n as u64) > (imm.bits() as u64)
                        }
                        _ => return Err("unsupported comparison".into()),
                    };
                    Word::Literal(result as i64)
                }
                D::Ternary {
                    opcode: O::Select,
                    args: [pred, t, e],
                } => get(if is_zero(get(pred)?)? { e } else { t })?,
                D::Unary {
                    opcode: op @ (O::Ireduce | O::Uextend | O::Sextend),
                    arg,
                } if integer(ty()) && integer(d.value_type(arg)) => {
                    let bits = ty().bits().min(d.value_type(arg).bits());
                    let signed = op == O::Sextend;
                    match get(arg)? {
                        Word::Literal(x) => {
                            let high = x << (64 - bits);
                            Word::Literal(if signed {
                                high >> (64 - bits)
                            } else {
                                ((high as u64) >> (64 - bits)) as i64
                            })
                        }
                        w => {
                            ops.push((w, Op::Extend(bits, signed)));
                            Word::Derived(ops.len() - 1)
                        }
                    }
                }
                D::Binary {
                    opcode: op @ (O::Rotl | O::Rotr),
                    args: [value, count],
                } if integer(ty()) && integer(d.value_type(count)) => {
                    let amount = get(count)?;
                    if matches!(amount, Word::Derived(_)) {
                        return Err("computed rotation count".into());
                    }
                    ops.push((get(value)?, Op::Rotate(ty().bits(), amount, op == O::Rotl)));
                    Word::Derived(ops.len() - 1)
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } => {
                    let [v] = d.inst_args(i) else {
                        return Err("non-scalar return".into());
                    };
                    return Ok((test, get(*v)?));
                }
                op => {
                    let edge = match op {
                        D::Jump { destination, .. } => destination,
                        D::Brif { blocks, arg, .. } => blocks[is_zero(get(arg)?)? as usize],
                        D::BranchTable { table, arg, .. } => {
                            let Word::Literal(n) = get(arg)? else {
                                return Err("dynamic jump table".into());
                            };
                            let table = &d.jump_tables[table];
                            table
                                .as_slice()
                                .get(n as usize)
                                .copied()
                                .unwrap_or_else(|| table.default_block())
                        }
                        _ => return Err(format!("unsupported scalar opcode {}", op.opcode())),
                    };
                    if edge.len(&d.value_lists) != 0 {
                        return Err("block arguments".into());
                    }
                    block = edge.block(&d.value_lists);
                    continue 'cfg;
                }
            };
            values.insert(d.first_result(i), value);
        }
        return Err("unterminated scalar block".into());
    }
}

fn integer(t: crate::ir::Type) -> bool {
    matches!(t, types::I8 | types::I16 | types::I32 | types::I64)
}

/// Derive a single comparison and two result sources from a scalar CLIF leaf.
pub fn lower(f: &Function) -> Result<Choice, String> {
    crate::verify_function(f, &crate::settings::Flags::new(crate::settings::builder()))
        .map_err(|e| format!("{e}"))?;
    if f.signature.params.len() > 8
        || f.signature.params.iter().any(|p| !integer(p.value_type))
        || f.signature.returns.len() != 1
        || !integer(f.signature.returns[0].value_type)
    {
        return Err("invalid scalar CLIF signature".into());
    }
    let mut ops = Vec::new();
    let (lane, zero) = path(f, true, &mut ops)?;
    let (other, nonzero) = path(f, false, &mut ops)?;
    if lane != other {
        return Err("inconsistent predicate".into());
    }
    Ok(Choice {
        lane,
        zero,
        nonzero,
        ops,
    })
}
