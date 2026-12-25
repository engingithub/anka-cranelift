//! Motor PAL projections. Only verified runtime calls cross the guest ABI.
use super::{abort, stdout, typed_module, Frame};
use anka::anka64::{
    isa::{Asm64, Cond, R0, R1, R4},
    os::SYS_EXIT,
};
use cranelift_codegen::{
    ir::{types, ExternalName, Function, InstructionData as D, Opcode as O, TrapCode},
    settings, verify_function,
};

pub fn emit_motor(f: &Function, name: &str, runtime: Option<u32>) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let blocks = f.layout.blocks().collect::<Vec<_>>();
    let ops = blocks
        .iter()
        .flat_map(|&b| f.layout.block_insts(b))
        .filter(|&i| d.insts[i].opcode() != O::Nop)
        .collect::<Vec<_>>();
    let inputs = d.block_params(blocks[0]);
    let calls = |i| {
        let D::Call {
            opcode: O::Call,
            func_ref,
            ..
        } = d.insts[i]
        else {
            return false;
        };
        let ExternalName::User(key) = d.ext_funcs[func_ref].name else {
            return false;
        };
        let target = &f.params.user_named_funcs()[key];
        target.namespace == 0 && Some(target.index) == runtime
    };
    let trap =
        |i, n| matches!(d.insts[i],D::Trap{opcode:O::Trap,code} if code==TrapCode::unwrap_user(n));
    let jump = |i, b: usize| matches!(d.insts[i],D::Jump{destination,..} if Some(&destination.block(&d.value_lists))==blocks.get(b));
    let invalid = || "unsupported Motor PAL data flow".to_string();
    match name {
        "abort_internal" => {
            let [j, t] = ops[..] else {
                return Err(invalid());
            };
            if !inputs.is_empty() || !jump(j, 1) || !trap(t, 2) {
                return Err(invalid());
            }
            // Motor's intrinsic has no numeric status. Anka policy terminates
            // this job with 101, the same terminal action as the Xous probe.
            abort::emit_exit_status(101)
        }
        "motor_exit" | "exit" => {
            let [arg] = inputs[..] else {
                return Err(invalid());
            };
            let [j, c, t] = ops[..] else {
                return Err(invalid());
            };
            let [code] = d.inst_args(c) else {
                return Err(invalid());
            };
            if !jump(j, 1)
                || !calls(c)
                || !trap(t, 1)
                || d.value_type(arg) != types::I32
                || d.resolve_aliases(*code) != arg
            {
                return Err(invalid());
            }
            // The protected board lacks a scalar register move. Preserve
            // the low 32 bits of the signed exit code through a private local.
            let mut a = Asm64::new();
            a.pframe(0);
            a.plocal(R4, 0);
            a.pwrite(R0, R4, 4);
            a.pread(R1, R4, 4);
            a.movi(R0, SYS_EXIT as i32);
            a.trap(0);
            a.bcc(Cond::Al, 0);
            a.punframe();
            a.ret();
            typed_module(&a.to_bytes(), &Frame::fixture(), name, &[], &[1], &[])
        }
        "stdout_write" => {
            let [_, ptr, len] = inputs[..] else {
                return Err(invalid());
            };
            let [j1, fd, addr, c, j2, load, map, s0, s1, j3, l0, l1, ret] = ops[..] else {
                return Err(invalid());
            };
            let [dest, number, data, count] = d.inst_args(c) else {
                return Err(invalid());
            };
            if !jump(j1, 1)
                || !jump(j2, 2)
                || !jump(j3, 3)
                || !calls(c)
                || !matches!(d.insts[fd],D::UnaryImm{opcode:O::Iconst,imm} if imm.bits()==1)
                || d.first_result(fd) != *number
                || d.value_type(*number) != types::I32
                || d.resolve_aliases(*data) != ptr
                || d.resolve_aliases(*count) != len
                || d.first_result(addr) != *dest
                || d.insts[addr] != d.insts[load]
                || d.insts[addr].opcode() != O::StackAddr
                || d.insts[map].opcode() != O::Call
                || d.inst_args(map) != [d.first_result(load)]
                || d.insts[ret].opcode() != O::Return
                || d.inst_args(ret) != [d.first_result(l0), d.first_result(l1)]
            {
                return Err(invalid());
            }
            let [r0, r1] = d.inst_results(map) else {
                return Err(invalid());
            };
            for (s, l, r) in [(s0, l0, r0), (s1, l1, r1)] {
                let D::StackStore {
                    stack_slot,
                    offset,
                    arg,
                    ..
                } = d.insts[s]
                else {
                    return Err(invalid());
                };
                if arg != *r
                    || !matches!(d.insts[l],D::StackLoad{stack_slot:slot,offset:off,..} if slot==stack_slot && off==offset)
                {
                    return Err(invalid());
                }
            }
            stdout::emit_sys_write()
        }
        _ => Err(invalid()),
    }
}
