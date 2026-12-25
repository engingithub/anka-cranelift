//! Specialize the pinned Rust Write result match to the scalar PAL contract.
use super::{stdout, typed_module, Frame};
use anka::anka64::isa::{Asm64, Cond};
use cranelift_codegen::{
    ir::{condcodes::IntCC, ExternalName, Function, InstructionData as D, Opcode as O, TrapCode},
    settings, verify_function,
};

pub fn emit_guest(
    f: &Function,
    write: u32,
    exit: u32,
    message: [u8; 8],
) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let bad = || "unrecognized guest write/exit control flow".to_string();
    let blocks = f.layout.blocks().collect::<Vec<_>>();
    let [entry, body, tag, dispatch, fail, count, ok, cold] = blocks[..] else {
        return Err(bad());
    };
    let ops = |b| {
        f.layout
            .block_insts(b)
            .filter(|&i| d.insts[i].opcode() != O::Nop)
            .collect::<Vec<_>>()
    };
    let codes = |b| {
        ops(b)
            .iter()
            .map(|&i| d.insts[i].opcode())
            .collect::<Vec<_>>()
    };
    let call = |i, id| {
        let D::Call { func_ref, .. } = d.insts[i] else {
            return false;
        };
        let ExternalName::User(k) = d.ext_funcs[func_ref].name else {
            return false;
        };
        let callee = &f.params.user_named_funcs()[k];
        callee.namespace == 0 && callee.index == id
    };
    let imm = |i| match d.insts[i] {
        D::UnaryImm {
            opcode: O::Iconst,
            imm,
        } => Some(imm.bits()),
        _ => None,
    };
    let terminal = |b| -> Option<i32> {
        let [v, c, t] = ops(b)[..] else { return None };
        if !call(c, exit)
            || d.inst_args(c) != [d.first_result(v)]
            || !matches!(d.insts[t],D::Trap{code,..} if code==TrapCode::unwrap_user(1))
        {
            return None;
        }
        i32::try_from(imm(v)?)
            .ok()
            .filter(|v| (0..=131071).contains(v))
    };
    let success = terminal(ok).ok_or_else(bad)?;
    let failure = terminal(fail).ok_or_else(bad)?;
    if codes(entry) != [O::Jump]
        || codes(body)
            != [
                O::SymbolValue,
                O::StackAddr,
                O::Load,
                O::Store,
                O::Iconst,
                O::StackAddr,
                O::Iconst,
                O::Call,
                O::StackStore,
                O::StackStore,
                O::Jump,
            ]
        || codes(tag) != [O::StackLoad, O::IcmpImm, O::Brif]
        || codes(dispatch) != [O::Ireduce, O::BrTable]
        || codes(count) != [O::StackLoad, O::IcmpImm, O::Brif]
        || codes(cold) != [O::Trap]
    {
        return Err(bad());
    }
    let b = ops(body);
    let c = ops(count);
    if !call(b[7], write)
        || imm(b[6]) != Some(8)
        || d.insts[b[1]] != d.insts[b[5]]
        || d.inst_args(b[2]) != [d.first_result(b[0])]
        || d.inst_args(b[3]) != [d.first_result(b[2]), d.first_result(b[1])]
        || d.inst_args(b[7])
            != [
                d.first_result(b[4]),
                d.first_result(b[5]),
                d.first_result(b[6]),
            ]
        || !matches!(d.insts[c[1]],D::IntCompareImm{cond:IntCC::Equal,imm,arg,..} if imm.bits()==8 && arg==d.first_result(c[0]))
        || !matches!(&d.insts[c[2]],D::Brif{blocks,arg,..} if *arg==d.first_result(c[1]) && blocks[0].block(&d.value_lists)==ok && blocks[1].block(&d.value_lists)==fail)
    {
        return Err(bad());
    }
    let [discriminant, value] = d.inst_results(b[7])[..] else {
        return Err(bad());
    };
    for (store, load, result) in [(b[8], ops(tag)[0], discriminant), (b[9], c[0], value)] {
        let D::StackStore {
            stack_slot,
            offset,
            arg,
            ..
        } = d.insts[store]
        else {
            return Err(bad());
        };
        if arg != result
            || !matches!(d.insts[load],D::StackLoad{stack_slot:s,offset:o,..} if s==stack_slot && o==offset)
        {
            return Err(bad());
        }
    }

    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 0);
    a.movi(7, 2);
    for (i, pair) in message.chunks_exact(2).enumerate() {
        if i != 0 {
            a.padd(2, 2, 7);
        }
        a.movi(6, u16::from_le_bytes(pair.try_into().unwrap()) as i32);
        a.pwrite(6, 2, 2);
    }
    a.plocal(2, 0);
    a.movi(0, 0);
    a.movi(4, 8);
    let site = (a.here() * 4) as u64;
    a.call(0);
    // R0 holds the count or u64::MAX. Only Ok(8) is successful.
    a.cmpi(0, 8);
    a.bcc(Cond::Eq, 3);
    a.movi(1, failure);
    a.bcc(Cond::Al, 2);
    a.movi(1, success);
    super::abort::exit_trap(&mut a);
    typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(stdout::NAME, site)],
        &[],
        stdout::PARAMS,
    )
}
