//! Map one checked CLIF stack origin to a protected caller local.
use super::{Frame, call_clobbers, typed_module};
use crate::plan::{Instruction::*, SCRATCH, SLOT, Step::Protected};
use anka::anka64::isa::Asm64;
use cranelift_codegen::{
    ir::{Endianness, ExternalName, Function, InstructionData as D, Opcode as O, types},
    isa::riscv64::anka::borrow::allocate_borrow,
    settings, verify_function,
};
use regalloc2::{Allocation, Edit, Function as _, Inst, ProgPoint};

fn admit(f: &Function, target: Option<u32>) -> Option<()> {
    let d = &f.dfg;
    if !matches!(&f.signature.params[..], [arg] if arg.value_type == types::I64)
        || !matches!(&f.signature.returns[..], [ret] if ret.value_type == types::I64)
    {
        return None;
    }
    // Walk the unique jump chain. Refuse branches, cycles, extra effects
    // and block parameters rather than inferring provenance from CLIF i64.
    let mut block = f.layout.entry_block()?;
    let [input] = d.block_params(block)[..] else {
        return None;
    };
    let mut ops = Vec::new();
    let mut seen = Vec::new();
    loop {
        if seen.contains(&block) {
            return None;
        }
        seen.push(block);
        let mut next = None;
        for i in f.layout.block_insts(block) {
            match d.insts[i] {
                D::NullAry { opcode: O::Nop } => (),
                D::Jump {
                    opcode: O::Jump,
                    destination,
                } if destination.len(&d.value_lists) == 0 => {
                    next = Some(destination.block(&d.value_lists))
                }
                _ => ops.push(i),
            }
        }
        let Some(b) = next else { break };
        block = b;
    }
    let resolve = |v| d.resolve_aliases(v);
    let (origin, load, ret) = if let Some(id) = target {
        let [store, addr, call, load, ret] = ops[..] else {
            return None;
        };
        let D::StackStore {
            opcode: O::StackStore,
            arg,
            stack_slot,
            offset,
        } = d.insts[store]
        else {
            return None;
        };
        if resolve(arg) != input
            || i32::from(offset) != 0
            || f.sized_stack_slots[stack_slot].size != 8
        {
            return None;
        }
        if !matches!(d.insts[addr],D::StackLoad{opcode:O::StackAddr,stack_slot:s,offset}
            if s==stack_slot && i32::from(offset)==0)
        {
            return None;
        }
        let origin = d.first_result(addr);
        let D::Call {
            opcode: O::Call,
            func_ref,
            ..
        } = d.insts[call]
        else {
            return None;
        };
        let ext = &d.ext_funcs[func_ref];
        let ExternalName::User(key) = ext.name else {
            return None;
        };
        let symbol = &f.params.user_named_funcs()[key];
        if symbol.namespace != 0
            || symbol.index != id
            || d.signatures[ext.signature] != f.signature
            || !matches!(d.inst_args(call),[v] if resolve(*v)==origin)
        {
            return None;
        }
        (origin, load, ret)
    } else {
        let [load, ret] = ops[..] else { return None };
        (input, load, ret)
    };
    let D::Load {
        opcode: O::Load,
        arg,
        offset,
        flags,
    } = d.insts[load]
    else {
        return None;
    };
    (resolve(arg) == origin
        && i32::from(offset) == 0
        && flags.notrap()
        && flags.endianness(Endianness::Little) == Endianness::Little
        && d.value_type(d.first_result(load)) == types::I64
        && d.insts[ret].opcode() == O::Return
        && matches!(d.inst_args(ret),[v] if resolve(*v)==d.first_result(load)))
    .then_some(())
}

fn spill(frame: &Frame, target: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
    let f = allocate_borrow(crate::machine(), target)?;
    let mut ctx = regalloc2::Ctx::default();
    let out = crate::allocate_in(&f, &mut ctx)?;
    let [
        (save, Edit::Move { from, to: slot }),
        (load, Edit::Move { from: source, to }),
    ] = out.edits.as_slice()
    else {
        return Err(format!("unexpected borrow edits {:?}", out.edits));
    };
    if f.inst_clobbers(Inst::new(2)) != call_clobbers()
        || out.num_spillslots != 2
        || *from != Allocation::reg(crate::LOW)
        || *to != Allocation::reg(crate::HIGH)
        || slot != source
        || slot.as_stack().map(|s| s.index()) != Some(0)
        || *save != ProgPoint::before(Inst::new(2))
        || *load != ProgPoint::before(Inst::new(3))
        || frame.spill_indices().next() != Some(SLOT)
    {
        return Err(format!("invalid borrow spill {:?}", out.edits));
    }
    let encode = |op| {
        crate::encoding::assemble(&[
            Protected(Plocal {
                dst: SCRATCH,
                index: SLOT,
            }),
            Protected(op),
        ])
    };
    let save = encode(Pstore {
        src: crate::audit::Location::R6.try_into()?,
        address: SCRATCH,
        disp: 0,
    })?;
    let load = encode(Pload {
        dst: crate::audit::Location::R8.try_into()?,
        address: SCRATCH,
        disp: 0,
    })?;
    Ok((save, load))
}

pub fn emit_borrow(
    f: &Function,
    name: &str,
    target: Option<(&str, u32)>,
) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    admit(f, target.map(|(_, id)| id)).ok_or("unsupported shared borrow data flow")?;
    let frame = Frame::fixture();
    let mut a = Asm64::new();
    a.pframe(0);
    let Some((symbol, id)) = target else {
        a.pread(0, 0, 8);
        a.punframe();
        a.ret();
        return typed_module(&a.to_bytes(), &frame, name, &[], &[1001], &[]);
    };
    let (save, load) = spill(&frame, id)?;
    // The linked board supplies the entry argument in R8. Rust calls use R0:R1.
    a.plocal(6, frame.scalar_slot(0)?);
    a.pwrite(8, 6, 8);
    a.pmov(0, 6);
    let mut call = Asm64::new();
    call.movi(6, 0); // kill the pre-call alias
    call.movi(10, 0);
    let site = (a.to_bytes().len() + save.len() + call.to_bytes().len()) as u64;
    call.call(0);
    call.movi(0, 0); // discard the callee result
    let mut end = Asm64::new();
    end.pread(0, 8, 8);
    end.punframe();
    end.ret();
    let code = [a.to_bytes(), save, call.to_bytes(), load, end.to_bytes()].concat();
    typed_module(&code, &frame, name, &[(symbol, site)], &[], &[1001])
}
