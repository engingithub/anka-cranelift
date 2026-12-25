//! Lower the Xous PAL's diverging call to the Anka64 exit intrinsic.
use super::{module, Frame};
use anka::anka64::{
    isa::{Asm64, Cond, R0, R1},
    os::SYS_EXIT,
};
use cranelift_codegen::{
    ir::{types, ExternalName, Function, InstructionData as D, Opcode as O, TrapCode},
    settings, verify_function,
};

pub fn emit_abort(f: &Function, exit_id: u32) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let status = || -> Option<i32> {
        if !f.signature.params.is_empty() || !f.signature.returns.is_empty() {
            return None;
        }
        let [entry, body] = f.layout.blocks().collect::<Vec<_>>()[..] else {
            return None;
        };
        let ops = |b| {
            f.layout
                .block_insts(b)
                .filter(|&i| d.insts[i].opcode() != O::Nop)
                .collect::<Vec<_>>()
        };
        let [jump] = ops(entry)[..] else { return None };
        let D::Jump { destination, .. } = d.insts[jump] else {
            return None;
        };
        if destination.block(&d.value_lists) != body || !d.block_params(body).is_empty() {
            return None;
        }
        let [constant, call, trap] = ops(body)[..] else {
            return None;
        };
        let D::UnaryImm {
            opcode: O::Iconst,
            imm,
        } = d.insts[constant]
        else {
            return None;
        };
        let D::Call {
            opcode: O::Call,
            func_ref,
            ..
        } = d.insts[call]
        else {
            return None;
        };
        let D::Trap {
            opcode: O::Trap,
            code,
        } = d.insts[trap]
        else {
            return None;
        };
        let callee = &d.ext_funcs[func_ref];
        let ExternalName::User(name) = callee.name else {
            return None;
        };
        let target = &f.params.user_named_funcs()[name];
        let sig = &d.signatures[callee.signature];
        let arg = d.first_result(constant);
        if target.namespace != 0
            || target.index != exit_id
            || code != TrapCode::unwrap_user(1)
            || sig.params.len() != 1
            || !sig.returns.is_empty()
            || d.value_type(arg) != types::I32
            || d.inst_args(call) != [arg]
            || !(0..=131071).contains(&imm.bits())
        {
            return None;
        }
        Some(imm.bits() as i32)
    };
    let value =
        status().ok_or("expected one non-returning exit with a nonnegative MOVI constant")?;
    emit_exit_status(value)
}

pub(super) fn emit_exit_status(value: i32) -> Result<Vec<u8>, String> {
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(R1, value);
    exit_trap(&mut a);
    module(&a.to_bytes(), &Frame::fixture(), "abort_internal", &[])
}

pub(super) fn exit_trap(a: &mut Asm64) {
    a.movi(R0, SYS_EXIT as i32);
    a.trap(0);
    // SYS_EXIT consumes the context. Never return even on an erroneous resume.
    // The v7 validator still requires a structural PUNFRAME/RET exit.
    a.bcc(Cond::Al, 0);
    a.punframe();
    a.ret();
}
