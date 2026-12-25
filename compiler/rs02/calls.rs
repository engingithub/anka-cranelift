//! Register-only Rust calls and shared byte slices. Keep live SSA values
//! in private locals, so argument permutations and caller clobbers are safe.
use super::super::{Frame, typed_calls};
use super::{Imports, Scalar, extend};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    ir::{ExternalName, Function, InstructionData as D, Opcode as O, Value, types},
    settings, verify_function,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Home {
    Scalar(u32),
    // Pointer local 1, tied to this length local. Never materialize the
    // CLIF pointer as an integer, even for an apparent i64 bit copy.
    Slice(u32),
}

fn save(a: &mut Asm64, next: &mut u32, r: u8) -> Home {
    let slot = if *next == 0 { 0 } else { *next + 1 };
    *next += 1;
    a.plocal(10, slot);
    a.pwrite(r, 10, 8);
    Home::Scalar(slot)
}
fn load(a: &mut Asm64, home: Home, r: u8) -> Result<(), String> {
    let Home::Scalar(slot) = home else {
        return Err("slice authority used as integer".into());
    };
    a.plocal(10, slot);
    a.pread(r, 10, 8);
    Ok(())
}

// Each argument has one CLIF value except &[u8], which has two. In
// Anka's register ABI a pointer starts on an even lane and takes two.
fn layout(params: &[Option<Scalar>]) -> Result<(Vec<u64>, Vec<u8>), String> {
    let mut tags = vec![];
    let mut regs = vec![];
    let mut r = 0;
    for param in params {
        if param.is_none() {
            if tags.contains(&1001) {
                return Err("multiple protected slices".into());
            }
            r = (r + 1) & !1;
            tags.push(1001);
            regs.push(r);
            r += 2;
        }
        tags.push(1);
        regs.push(r);
        r += 1;
    }
    if r > 8 {
        return Err("stack arguments unsupported".into());
    }
    Ok((tags, regs))
}

pub(super) fn emit(
    f: &Function,
    name: &str,
    params: &[Option<Scalar>],
    result: Scalar,
    imports: &Imports,
) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let mut block = f.layout.entry_block().ok_or("missing entry")?;
    let inputs = d.block_params(block);
    let (export, regs) = layout(params)?;
    let matches = |v: Value, bits: u32| d.value_type(v).is_int() && d.value_type(v).bits() == bits;
    if inputs.len() != regs.len() || f.signature.returns.len() != 1 {
        return Err("invalid call signature".into());
    }
    let mut homes = BTreeMap::new();
    let mut next = 0;
    let mut a = Asm64::new();
    a.pframe(0);
    let mut k = 0;
    for param in params {
        let r = regs[k];
        if let Some((bits, _)) = param {
            if !matches(inputs[k], *bits) {
                return Err("scalar argument layout".into());
            }
            homes.insert(inputs[k], save(&mut a, &mut next, r));
            k += 1;
        } else {
            if !matches(inputs[k], 64) || !matches(inputs[k + 1], 64) {
                return Err("slice layout".into());
            }
            // PADD authenticates even a zero displacement and permits
            // one-past. A negative signed displacement cannot be a Rust
            // length. Invalidate its base before the mandatory tag check.
            a.cmpi(r + 2, 0);
            a.bcc(Cond::Ge, 2);
            a.movi(r, 0);
            a.padd(8, r, r + 2);
            a.movi(8, 0);
            a.plocal(10, 1);
            a.pstore(r, 10, 0);
            let len = save(&mut a, &mut next, r + 2);
            let Home::Scalar(slot) = len else {
                unreachable!()
            };
            homes.insert(inputs[k], Home::Slice(slot));
            homes.insert(inputs[k + 1], len);
            k += 2;
        }
    }
    let mut calls = vec![];
    let mut signatures = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut stack = BTreeMap::new();
    'blocks: loop {
        if !seen.insert(block) {
            return Err("loop in call path".into());
        }
        for i in f.layout.block_insts(block) {
            let get = |v| {
                homes
                    .get(&d.resolve_aliases(v))
                    .copied()
                    .ok_or("unknown call operand")
            };
            let args = d.inst_args(i);
            match d.insts[i] {
                D::NullAry { opcode: O::Nop } => continue,
                D::Jump { destination, .. } if destination.len(&d.value_lists) == 0 => {
                    block = destination.block(&d.value_lists);
                    continue 'blocks;
                }
                D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                } if (-131072..=131071).contains(&imm.bits()) => a.movi(0, imm.bits() as i32),
                D::Unary {
                    opcode: op @ (O::Ireduce | O::Uextend | O::Sextend),
                    arg,
                } => {
                    load(&mut a, get(arg)?, 0)?;
                    let bits = d
                        .value_type(arg)
                        .bits()
                        .min(d.value_type(d.first_result(i)).bits());
                    extend(&mut a, 0, bits, op == O::Sextend);
                }
                D::StackStore {
                    arg,
                    stack_slot,
                    offset,
                    ..
                } if matches(arg, 64) && i32::from(offset) % 8 == 0 => {
                    stack.insert((stack_slot, i32::from(offset)), get(arg)?);
                    continue;
                }
                D::StackLoad {
                    stack_slot, offset, ..
                } if matches(d.first_result(i), 64) => {
                    let h = *stack
                        .get(&(stack_slot, i32::from(offset)))
                        .ok_or("unknown stack value")?;
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if i32::from(offset) == 0
                    && flags.notrap()
                    && d.value_type(d.first_result(i)) == types::I8 =>
                {
                    let Home::Slice(len) = get(arg)? else {
                        return Err("unprotected byte load".into());
                    };
                    load(&mut a, Home::Scalar(len), 0)?;
                    a.plocal(10, 1);
                    a.pload(8, 10, 0);
                    a.cmpi(0, 0);
                    a.bcc(Cond::Ne, 2);
                    a.movi(8, 0);
                    a.pread(0, 8, 1);
                }
                D::Call {
                    opcode: O::Call,
                    func_ref,
                    ..
                } => {
                    let ext = &d.ext_funcs[func_ref];
                    let ExternalName::User(key) = ext.name else {
                        return Err("non-Rust call target".into());
                    };
                    let symbol = &f.params.user_named_funcs()[key];
                    if symbol.namespace != 0 {
                        return Err("invalid call namespace".into());
                    }
                    let (target, params, ret) = imports
                        .get(&symbol.index)
                        .ok_or("unsupported direct call ABI")?;
                    if target == name {
                        return Err("recursive import unsupported".into());
                    }
                    let (tags, regs) = layout(params)?;
                    if args.len() != regs.len()
                        || d.inst_results(i).len() != 1
                        || !matches(d.first_result(i), ret.0)
                    {
                        return Err("call signature mismatch".into());
                    }
                    let mut j = 0;
                    for param in params {
                        let r = regs[j];
                        if let Some((width, signed)) = param {
                            if !matches(args[j], *width) {
                                return Err("call width mismatch".into());
                            }
                            load(&mut a, get(args[j])?, r)?;
                            extend(&mut a, r, *width, *signed);
                            j += 1;
                        } else {
                            let Home::Slice(len) = get(args[j])? else {
                                return Err("unprotected slice argument".into());
                            };
                            if get(args[j + 1])? != Home::Scalar(len) {
                                return Err("mismatched slice length".into());
                            }
                            a.plocal(10, 1);
                            a.pload(r, 10, 0);
                            load(&mut a, Home::Scalar(len), r + 2)?;
                            j += 2;
                        }
                    }
                    if signatures
                        .insert(target.as_str(), tags.clone())
                        .is_some_and(|old| old != tags)
                    {
                        return Err("conflicting import types".into());
                    }
                    calls.push((target.as_str(), a.here() as u64 * 4));
                    a.call(0);
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } => {
                    let [v] = args else {
                        return Err("non-scalar return".into());
                    };
                    if !matches(*v, result.0) {
                        return Err("return width mismatch".into());
                    }
                    load(&mut a, get(*v)?, 0)?;
                    extend(&mut a, 0, result.0, result.1);
                    a.punframe();
                    a.ret();
                    return typed_calls(
                        &a.to_bytes(),
                        &Frame::call(next as usize)?,
                        name,
                        &calls,
                        &export,
                        |symbol| &signatures[symbol],
                    );
                }
                op => return Err(format!("unsupported call-path opcode {}", op.opcode())),
            }
            let value = d.first_result(i);
            if !matches!(
                d.value_type(value),
                types::I8 | types::I16 | types::I32 | types::I64
            ) {
                return Err("unsupported call value".into());
            }
            homes.insert(value, save(&mut a, &mut next, 0));
        }
        return Err("unterminated call path".into());
    }
}
