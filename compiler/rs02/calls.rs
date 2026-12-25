//! Register-only Rust calls and shared byte slices. Keep live SSA values
//! in private locals, so argument permutations and caller clobbers are safe.
use super::super::{Frame, typed_calls};
use super::{Imports, Scalar, extend};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    dominator_tree::DominatorTree,
    flowgraph::ControlFlowGraph,
    ir::{Block, BlockCall},
};
use cranelift_codegen::{
    ir::{ExternalName, Function, InstructionData as D, Opcode as O, Value, types},
    settings, verify_function,
};
use std::collections::BTreeMap;
#[path = "alu.rs"]
pub(super) mod alu;
#[path = "data.rs"]
mod data;
fn literal(a: &mut Asm64, sites: &mut Vec<(u64, u32)>, id: u32, r: u8) {
    a.movi(0, 29);
    sites.push((a.here() as u64 * 4, id));
    a.trap(0);
    if r != 0 {
        a.pmov(r, 0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Home {
    Scalar(u32),
    // Pointer local 1, tied to this length local. Never materialize the
    // CLIF pointer as an integer, even for an apparent i64 bit copy.
    Slice(u32),
    Data(u32),
    Fields(u32),
    Location(u32),
}

struct Slots {
    count: u32,
    pointers: u32,
}
fn reserve(next: &mut Slots) -> Home {
    let slot = if next.count == 0 {
        0
    } else {
        next.count + next.pointers
    };
    next.count += 1;
    Home::Scalar(slot)
}
fn store(a: &mut Asm64, h: Home, r: u8) {
    let Home::Scalar(slot) = h else {
        unreachable!()
    };
    a.plocal(10, slot);
    a.pwrite(r, 10, 8);
}
fn save(a: &mut Asm64, next: &mut Slots, r: u8) -> Home {
    let h = reserve(next);
    store(a, h, r);
    h
}
fn load(a: &mut Asm64, home: Home, r: u8) -> Result<(), String> {
    if matches!(home, Home::Data(_)) {
        return Err("data authority used as integer".into());
    }
    let Home::Scalar(slot) = home else {
        return Err("slice authority used as integer".into());
    };
    a.plocal(10, slot);
    a.pread(r, 10, 8);
    Ok(())
}

// Each argument has one CLIF value except &[u8], which has two. In
// Anka's register ABI a pointer starts on an even lane and takes two.
fn layout(params: &[Option<Scalar>], hidden: bool) -> Result<(Vec<u64>, Vec<u8>), String> {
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
    if hidden {
        r = (r + 1) & !1;
        tags.push(1001);
        regs.push(r);
        r += 2;
    }
    if r > 8 {
        return Err("stack arguments unsupported".into());
    }
    Ok((tags, regs))
}

// Displacements are signed instruction counts relative to the branch.
fn patch(a: &mut Asm64, site: i32, cond: Cond, target: i32) -> Result<(), String> {
    let delta = target - site;
    if !(-(1 << 21)..1 << 21).contains(&delta) {
        return Err("branch out of range".into());
    }
    let mut b = Asm64::new();
    b.bcc(cond, delta);
    a.words_mut()[site as usize] = b.words_mut()[0];
    Ok(())
}

fn edge(
    a: &mut Asm64,
    f: &Function,
    homes: &BTreeMap<Value, Home>,
    dest: BlockCall,
    jumps: &mut Vec<(i32, Block)>,
) -> Result<(), String> {
    let d = &f.dfg;
    let target = dest.block(&d.value_lists);
    // Read every source before overwriting any parameter on a back edge.
    if dest.len(&d.value_lists) > 8 {
        return Err("too many block arguments".into());
    }
    for (i, arg) in dest.args(&d.value_lists).enumerate() {
        let value = arg.as_value().ok_or("exception block argument")?;
        let home = *homes
            .get(&d.resolve_aliases(value))
            .ok_or("unknown edge argument")?;
        load(a, home, i as u8)?;
    }
    for (i, p) in d.block_params(target).iter().enumerate() {
        store(a, homes[p], i as u8);
    }
    jumps.push((a.here(), target));
    a.bcc(Cond::Al, 0);
    Ok(())
}

pub(super) fn emit(
    f: &Function,
    name: &str,
    params: &[Option<Scalar>],
    result: &[Scalar],
    incoming: bool,
    partial: bool,
    imports: &Imports,
    data: &super::Data,
) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let entry = f.layout.entry_block().ok_or("missing entry")?;
    let inputs = d.block_params(entry);
    let (export, regs) = layout(params, incoming)?;
    let matches = |v: Value, bits: u32| d.value_type(v).is_int() && d.value_type(v).bits() == bits;
    if inputs.len() != regs.len() || f.signature.returns.len() != result.len() {
        return Err("invalid call signature".into());
    }
    let mut homes = BTreeMap::new();
    let extra = incoming && params.contains(&None);
    let mut next = Slots {
        count: 0,
        pointers: 1 + u32::from(extra),
    };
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
    if incoming {
        if !matches(inputs[k], 64) {
            return Err("invalid caller location type".into());
        }
        // Preserve the original authority, including its nested file cell,
        // across all caller-saved register clobbers.
        let r = regs[k];
        a.movi(12, 32);
        a.padd(8, r, 12);
        a.movi(8, 0);
        a.plocal(10, next.pointers);
        a.pstore(r, 10, 0);
        homes.insert(inputs[k], Home::Location(next.pointers));
    }
    let mut sites = vec![];
    let mut units = std::collections::BTreeSet::new();
    let mut calls = vec![];
    let mut signatures = BTreeMap::new();
    let cfg = ControlFlowGraph::with_function(f);
    let dom = DominatorTree::with_function(f, &cfg);
    let order = dom.cfg_postorder();
    let mut labels = BTreeMap::new();
    let mut jumps = vec![];
    let mut returns = vec![];
    let mut trapped = false;
    for &block in order {
        if block != entry {
            for &v in d.block_params(block) {
                if !matches!(
                    d.value_type(v),
                    types::I8 | types::I16 | types::I32 | types::I64
                ) {
                    return Err("non-scalar block argument".into());
                }
                homes.insert(v, reserve(&mut next));
            }
        }
    }
    let mut stacks = BTreeMap::new();
    // Reverse postorder places dominating definitions before their uses.
    for &block in order.iter().rev() {
        labels.insert(block, a.here());
        // A symbolic stack slot is only inherited along a unique incoming
        // edge. Refuse loads requiring a memory merge at a join.
        let mut preds = cfg.pred_iter(block);
        let mut stack = match (preds.next(), preds.next()) {
            (Some(p), None) => stacks.get(&p.block).cloned().unwrap_or_default(),
            _ => BTreeMap::new(),
        };
        // Some variants leave the second field of the return place
        // uninitialized. Seed only that field and only for a Union lane.
        // Later stores overwrite the seed. A join still needs a real merge.
        if partial && block == entry {
            for &b in order {
                let Some(term) = f.layout.last_inst(b) else {
                    continue;
                };
                if d.insts[term].opcode() != O::Return {
                    continue;
                }
                let [tag, payload] = d.inst_args(term) else {
                    continue;
                };
                let field = |v| {
                    let inst = d.value_def(d.resolve_aliases(v)).inst()?;
                    let D::StackLoad {
                        stack_slot, offset, ..
                    } = d.insts[inst]
                    else {
                        return None;
                    };
                    Some((
                        stack_slot,
                        i64::from(i32::from(offset)),
                        i64::from(d.value_type(v).bytes()),
                    ))
                };
                if let (Some((slot, at, width)), Some(key)) = (field(*tag), field(*payload)) {
                    if slot == key.0 && at + width <= key.1 && !stack.contains_key(&key) {
                        a.movi(0, 0);
                        stack.insert(key, save(&mut a, &mut next, 0));
                    }
                }
            }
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
                D::UnaryGlobalValue {
                    opcode: O::SymbolValue,
                    global_value,
                } => {
                    let cranelift_codegen::ir::GlobalValueData::Symbol {
                        name: ExternalName::User(key),
                        offset,
                        tls: false,
                        ..
                    } = f.global_values[global_value]
                    else {
                        return Err("unsupported global value".into());
                    };
                    let sym = &f.params.user_named_funcs()[key];
                    if sym.namespace != 1
                        || offset.bits() != 0
                        || !data.contains_key(&sym.index)
                        || !matches(d.first_result(i), 64)
                    {
                        return Err("unsupported data symbol".into());
                    }
                    let id = sym.index;
                    homes.insert(
                        d.first_result(i),
                        if data[&id].2 {
                            Home::Fields(id)
                        } else {
                            Home::Data(id)
                        },
                    );
                    continue;
                }
                D::Jump { destination, .. } => {
                    edge(&mut a, f, &homes, destination, &mut jumps)?;
                    break;
                }
                D::BranchTable { arg, table, .. } => {
                    // Compare the unsigned index once per arm. Each taken
                    // edge performs its own parallel argument moves.
                    load(&mut a, get(arg)?, 0)?;
                    extend(&mut a, 0, 32, false);
                    let table = &d.jump_tables[table];
                    for (index, &dest) in table.as_slice().iter().enumerate() {
                        alu::constant(&mut a, 1, index as i64);
                        a.cmp(0, 1);
                        let site = a.here();
                        a.bcc(Cond::Ne, 0);
                        edge(&mut a, f, &homes, dest, &mut jumps)?;
                        let next = a.here();
                        patch(&mut a, site, Cond::Ne, next)?;
                    }
                    edge(&mut a, f, &homes, table.default_block(), &mut jumps)?;
                    break;
                }
                D::Brif { arg, blocks, .. } => {
                    load(&mut a, get(arg)?, 0)?;
                    extend(&mut a, 0, d.value_type(arg).bits(), false);
                    a.cmpi(0, 0);
                    let site = a.here();
                    a.bcc(Cond::Eq, 0);
                    edge(&mut a, f, &homes, blocks[0], &mut jumps)?;
                    let other = a.here();
                    patch(&mut a, site, Cond::Eq, other)?;
                    edge(&mut a, f, &homes, blocks[1], &mut jumps)?;
                    break;
                }
                D::UnaryImm {
                    opcode: O::Iconst,
                    imm,
                } => alu::constant(&mut a, 0, imm.bits()),
                D::IntCompare {
                    cond, args: [x, y], ..
                } => {
                    load(&mut a, get(x)?, 0)?;
                    load(&mut a, get(y)?, 1)?;
                    alu::compare(&mut a, cond, d.value_type(x).bits());
                }
                D::IntCompareImm { cond, arg, imm, .. } => {
                    load(&mut a, get(arg)?, 0)?;
                    alu::constant(&mut a, 1, imm.bits());
                    alu::compare(&mut a, cond, d.value_type(arg).bits());
                }
                D::Binary {
                    opcode,
                    args: [x, y],
                } => {
                    load(&mut a, get(x)?, 0)?;
                    load(&mut a, get(y)?, 1)?;
                    alu::binary(&mut a, opcode, d.value_type(x).bits())?;
                }
                D::BinaryImm64 { opcode, arg, imm } => {
                    load(&mut a, get(arg)?, 0)?;
                    alu::constant(&mut a, 1, imm.bits());
                    alu::binary(&mut a, opcode, d.value_type(arg).bits())?;
                }
                D::BinaryImm8 { opcode, arg, imm } => {
                    load(&mut a, get(arg)?, 0)?;
                    a.movi(1, imm as i32);
                    alu::binary(&mut a, opcode, d.value_type(arg).bits())?;
                }
                D::Ternary {
                    opcode: O::Select,
                    args: [p, t, e],
                } => {
                    load(&mut a, get(t)?, 0)?;
                    load(&mut a, get(p)?, 1)?;
                    extend(&mut a, 1, d.value_type(p).bits(), false);
                    a.cmpi(1, 0);
                    a.bcc(Cond::Ne, 3);
                    load(&mut a, get(e)?, 0)?;
                }
                D::Unary {
                    opcode: op @ (O::Ineg | O::Bnot),
                    arg,
                } => {
                    load(&mut a, get(arg)?, 0)?;
                    a.movi(1, if op == O::Ineg { 0 } else { -1 });
                    a.sub(0, 1, 0);
                    extend(&mut a, 0, d.value_type(arg).bits(), false);
                }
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
                } => {
                    let ty = d.value_type(arg);
                    if !ty.is_int() || ty.bits() > 64 {
                        return Err("invalid stack field".into());
                    }
                    let at = i64::from(i32::from(offset));
                    let width = i64::from(ty.bytes());
                    // An overlapping store invalidates the entire old
                    // symbolic home, including any pointer authority.
                    stack.retain(|&(slot, pos, len), _| {
                        slot != stack_slot || pos + len <= at || pos >= at + width
                    });
                    stack.insert((stack_slot, at, width), get(arg)?);
                    continue;
                }
                D::StackLoad {
                    stack_slot, offset, ..
                } => {
                    let ty = d.value_type(d.first_result(i));
                    if !ty.is_int() || ty.bits() > 64 {
                        return Err("invalid stack field".into());
                    }
                    let h = *stack
                        .get(&(
                            stack_slot,
                            i64::from(i32::from(offset)),
                            i64::from(ty.bytes()),
                        ))
                        .ok_or("unknown stack value")?;
                    homes.insert(d.first_result(i), h);
                    continue;
                }
                D::Load {
                    opcode: O::Load,
                    arg,
                    offset,
                    flags,
                } if flags.notrap() && matches!(get(arg)?, Home::Fields(_)) => {
                    let Home::Fields(id) = get(arg)? else {
                        unreachable!()
                    };
                    let ty = d.value_type(d.first_result(i));
                    if !ty.is_int() || ty.bits() > 64 {
                        return Err("invalid constant field".into());
                    }
                    let start =
                        usize::try_from(i32::from(offset)).map_err(|_| "negative field offset")?;
                    let len = ty.bytes() as usize;
                    let field = data[&id]
                        .0
                        .get(start..start + len)
                        .ok_or("constant field out of bounds")?;
                    let mut word = [0; 8];
                    word[..len].copy_from_slice(field);
                    alu::constant(&mut a, 0, i64::from_le_bytes(word));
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
                    if let Home::Data(id) = get(arg)? {
                        if data[&id].1.is_some() {
                            return Err("byte load from pointer record".into());
                        }
                        literal(&mut a, &mut sites, id, 0);
                        a.pread(0, 0, 1);
                    } else {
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
                    let (target, params, ret, hidden) = imports
                        .get(&symbol.index)
                        .ok_or("unsupported direct call ABI")?;
                    if target == name {
                        return Err("recursive import unsupported".into());
                    }
                    let (tags, regs) = layout(params, *hidden)?;
                    if args.len() != regs.len()
                        || d.inst_results(i).len() != ret.len()
                        || d.inst_results(i)
                            .iter()
                            .zip(ret)
                            .any(|(&v, ty)| !matches(v, ty.0))
                    {
                        return Err("call signature mismatch".into());
                    }
                    // SYS_LITERAL clobbers r0:r1. Materialize the last
                    // argument first, then restore earlier argument lanes.
                    if *hidden {
                        let r = *regs.last().unwrap();
                        match get(*args.last().unwrap())? {
                            Home::Data(id) if data[&id].1.is_some() => {
                                literal(&mut a, &mut sites, id, r)
                            }
                            Home::Location(slot) => {
                                a.plocal(10, slot);
                                a.pload(r, 10, 0);
                            }
                            _ => return Err("invalid caller location".into()),
                        }
                    }
                    if let Some(j) = params.iter().position(Option::is_none) {
                        if let Home::Data(id) = get(args[j])? {
                            if data[&id].1.is_some() || !matches(args[j + 1], 64) {
                                return Err("invalid static byte slice".into());
                            }
                            literal(&mut a, &mut sites, id, regs[j]);
                        }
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
                            if let Home::Data(_) = get(args[j])? {
                                // As with forwarded slices the callee validates
                                // the requested length against the tagged span.
                                load(&mut a, get(args[j + 1])?, r + 2)?;
                                j += 2;
                                continue;
                            }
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
                    if ret.is_empty() {
                        units.insert(target.as_str());
                    }
                    for (r, &v) in d.inst_results(i).iter().enumerate() {
                        homes.insert(v, save(&mut a, &mut next, r as u8));
                    }
                    continue;
                }
                D::Trap {
                    opcode: O::Trap, ..
                } => {
                    // Anka TRAP is a returning syscall gate. Use the PAL
                    // abort convention and contain even a spurious resume.
                    a.movi(1, 101);
                    a.movi(0, anka::anka64::os::SYS_EXIT as i32);
                    a.trap(0);
                    a.bcc(Cond::Al, 0);
                    trapped = true;
                    break;
                }
                D::MultiAry {
                    opcode: O::Return, ..
                } => {
                    if args.len() != result.len() || (args.is_empty() && !incoming) {
                        return Err("return arity mismatch".into());
                    }
                    for (r, (&v, &(bits, signed))) in args.iter().zip(result).enumerate() {
                        if !matches(v, bits) {
                            return Err("return width mismatch".into());
                        }
                        load(&mut a, get(v)?, r as u8)?;
                        extend(&mut a, r as u8, bits, signed);
                    }
                    returns.push(a.here());
                    a.bcc(Cond::Al, 0);
                    break;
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
        stacks.insert(block, stack);
    }
    for (site, target) in jumps {
        patch(&mut a, site, Cond::Al, labels[&target])?;
    }
    if returns.is_empty() && !trapped {
        return Err("no scalar return".into());
    }
    if result.is_empty() {
        units.insert(name);
    }
    // Protected frame manifests require this structural exit even
    // when every reachable path terminates in a trap.
    let exit = a.here();
    for site in returns {
        patch(&mut a, site, Cond::Al, exit)?;
    }
    a.punframe();
    a.ret();
    let object = typed_calls(
        &a.to_bytes(),
        &Frame::call(next.count as usize, extra)?,
        name,
        &calls,
        &export,
        |symbol| &signatures[symbol],
    )?;
    data::attach(object, data, &sites, &units)
}
