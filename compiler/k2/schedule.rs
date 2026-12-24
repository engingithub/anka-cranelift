//! Lower the verified short-circuit chain to protected byte reads.
//! Host offsets are used only as keys into rustc's field layout. Guest
//! offsets are ABI slots, independent of Process layout and Option niches.
use super::{typed_module, Frame};
use anka::anka64::isa::{Asm64, Cond, R0, R4, R6};
use cranelift_codegen::{
    ir::{types, Block, BlockCall, Function, InstructionData as D, Opcode as O},
    settings, verify_function,
};
pub const NAME: &str = "is_schedulable";
pub const PARAMS: &[u64] = &[1001];

fn fields(f: &Function, offsets: [u64; 8]) -> Option<Vec<usize>> {
    let d = &f.dfg;
    let ops = |b: Block| {
        f.layout
            .block_insts(b)
            .filter(|&i| d.insts[i].opcode() != O::Nop)
            .collect::<Vec<_>>()
    };
    let target = |b: BlockCall| b.block(&d.value_lists);
    let res = |i| d.first_result(i);
    let jump = |i| match d.insts[i] {
        D::Jump { destination, .. } => Some(target(destination)),
        _ => None,
    };
    let entry = f.layout.entry_block()?;
    let [input] = d.block_params(entry)[..] else {
        return None;
    };
    if d.value_type(input) != types::I64
        || f.signature.returns.len() != 1
        || f.signature.returns[0].value_type != types::I8
    {
        return None;
    }
    let [save, j] = ops(entry)[..] else {
        return None;
    };
    let D::StackStore {
        arg,
        stack_slot,
        offset,
        ..
    } = d.insts[save]
    else {
        return None;
    };
    if arg != input || i32::from(offset) != 0 {
        return None;
    }
    let mut block = jump(j)?;
    let mut reject = None;
    let mut order = vec![];
    for index in 0..8 {
        let body = ops(block);
        let (&home, rest) = body.split_first()?;
        if !matches!(d.insts[home],D::StackLoad{stack_slot:s,offset,..} if s==stack_slot && i32::from(offset)==0 && d.value_type(res(home))==types::I64)
        {
            return None;
        }
        let base = res(home);
        let (off, result, br) = if index == 6 {
            let [read, br] = *rest else { return None };
            let D::Load {
                opcode: O::Load,
                arg,
                offset,
                flags,
            } = d.insts[read]
            else {
                return None;
            };
            if arg != base || !flags.notrap() || d.value_type(res(read)) != types::I8 {
                return None;
            }
            (i32::from(offset) as u64, res(read), br)
        } else {
            let (off, addr, tail) = match rest {
                [i, tail @ ..] if d.insts[*i].opcode() == O::IaddImm => {
                    let D::BinaryImm64 { arg, imm, .. } = d.insts[*i] else {
                        return None;
                    };
                    if arg != base {
                        return None;
                    }
                    (imm.bits() as u64, res(*i), tail)
                }
                _ => (0, base, rest),
            };
            let (call, j, args) = match tail {
                &[symbol, c, j] if index == 0 && d.insts[symbol].opcode() == O::SymbolValue => {
                    (c, j, vec![addr, res(symbol)])
                }
                &[c, j] if index != 0 => (c, j, vec![addr]),
                _ => return None,
            };
            if d.insts[call].opcode() != O::Call
                || d.inst_args(call) != args
                || d.value_type(res(call)) != types::I8
            {
                return None;
            }
            let [end] = ops(jump(j)?)[..] else {
                return None;
            };
            (off, res(call), end)
        };
        let slot = offsets.iter().position(|&v| v == off)?;
        if order.contains(&slot) || (index == 0) != (slot == 0) || (index == 6) != (slot == 6) {
            return None;
        }
        order.push(slot);
        if index == 7 {
            if d.insts[br].opcode() != O::Return
                || d.inst_args(br).len() != 1
                || d.resolve_aliases(d.inst_args(br)[0]) != result
            {
                return None;
            }
            break;
        }
        let D::Brif { arg, blocks, .. } = d.insts[br] else {
            return None;
        };
        if d.resolve_aliases(arg) != result {
            return None;
        }
        // Option::is_none and equality must be true. The direct pause
        // flag has the opposite polarity. All failures return false.
        let fail = usize::from(index != 6);
        let bad = target(blocks[fail]);
        if *reject.get_or_insert(bad) != bad {
            return None;
        }
        block = target(blocks[1 - fail]);
    }
    let [zero, ret] = ops(reject?)[..] else {
        return None;
    };
    if !matches!(d.insts[zero],D::UnaryImm{opcode:O::Iconst,imm} if imm.bits()==0)
        || d.insts[ret].opcode() != O::Return
        || d.inst_args(ret) != [res(zero)]
    {
        return None;
    }
    Some(order)
}

pub fn emit_schedule(f: &Function, offsets: [u64; 8], running: u8) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let order = fields(f, offsets).ok_or("unsupported scheduler control flow or field access")?;
    let mut a = Asm64::new();
    a.pframe(0);
    let mut branches = vec![];
    for slot in order {
        let ptr = if slot == 0 {
            R0
        } else {
            a.movi(R4, slot as i32);
            a.padd(R6, R0, R4);
            R6
        };
        a.pread(R4, ptr, 1);
        a.cmpi(R4, if slot == 0 { running.into() } else { 0 });
        branches.push(a.here());
        a.bcc(Cond::Ne, 0);
    }
    a.movi(R0, 1);
    a.punframe();
    a.ret();
    let reject = a.here();
    a.movi(R0, 0);
    a.punframe();
    a.ret();
    for pc in branches {
        let mut patch = Asm64::new();
        patch.bcc(Cond::Ne, reject - pc);
        a.words_mut()[pc as usize] = patch.words_mut()[0];
    }
    typed_module(&a.to_bytes(), &Frame::fixture(), NAME, &[], PARAMS, &[])
}
