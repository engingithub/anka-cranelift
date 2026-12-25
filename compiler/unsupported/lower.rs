//! Specialized projections of the source-pinned unsupported PAL.
use super::{Frame, typed_module};
use anka::anka64::{
    isa::{Asm64, Cond},
    os::SYS_EXIT,
};
use cranelift_codegen::{
    ir::{Function, InstructionData as D, Opcode::*, TrapCode, types},
    settings, verify_function,
};

pub fn params(name: &str) -> &'static [u64] {
    if matches!(name, "stdout_write" | "stdin_read") {
        &[1, 1002, 1]
    } else {
        &[]
    }
}

pub fn emit_fallback(f: &Function, name: &str) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let blocks = f.layout.blocks().collect::<Vec<_>>();
    let inst = blocks
        .iter()
        .flat_map(|&b| f.layout.block_insts(b))
        .filter(|&i| d.insts[i].opcode() != Nop)
        .collect::<Vec<_>>();
    let ops = inst
        .iter()
        .map(|&i| d.insts[i].opcode())
        .collect::<Vec<_>>();
    let inputs = d.block_params(blocks[0]);
    let invalid = || format!("unrecognized fallback {name} {ops:?}");
    if blocks.len() != 2
        || !matches!(d.insts[f.layout.last_inst(blocks[0]).unwrap()],D::Jump{destination,..} if destination.block(&d.value_lists)==blocks[1])
    {
        return Err(invalid());
    }
    let literal = |i: usize| match d.insts[inst[i]] {
        D::UnaryImm {
            opcode: Iconst,
            imm,
        } => Some(imm.bits()),
        _ => None,
    };
    let trap = |n| matches!(d.insts[*inst.last().unwrap()],D::Trap{code,..} if code==TrapCode::unwrap_user(n));
    let mut a = Asm64::new();
    a.pframe(0);
    // The bitpacked ErrorKind is a check on host CLIF only. Never copy
    // host pointers, discriminants or sret layouts into guest objects.
    const UNSUPPORTED: i64 = 0x0024_0000_0003;
    match (name, ops.as_slice()) {
        ("cleanup" | "yield_now", [Jump, Return]) => a.movi(0, 0),
        ("errno" | "is_interrupted", [Jump, Iconst, Return]) if literal(1) == Some(0) => {
            a.movi(0, 0)
        }
        (
            "getcwd" | "current_exe" | "process_output" | "hostname" | "fs_exists",
            [
                Jump,
                Iconst,
                StackStore,
                StackLoad,
                Store,
                Iconst,
                Store,
                Return,
            ],
        ) if literal(1) == Some(UNSUPPORTED)
            && literal(5) == Some(if name == "fs_exists" { 1 } else { i64::MIN }) =>
        {
            a.movi(0, -1)
        }
        (
            "fs_unlink" | "lookup_host" | "pipe" | "stdout_flush",
            [
                Jump,
                Iconst,
                StackStore,
                StackLoad,
                StackStore,
                StackLoad,
                Return,
            ],
        ) => match (name, literal(1)) {
            ("stdout_flush", Some(0)) => a.movi(0, 0),
            (_, Some(UNSUPPORTED)) if name != "stdout_flush" => a.movi(0, -1),
            _ => return Err(invalid()),
        },
        // cg_clif materializes these constants via a host allocation.
        // Specialize only the three reviewed bodies, checked by oracle.rs.
        (
            "available_parallelism" | "current_os_id" | "stdin_read",
            [
                Jump,
                SymbolValue,
                Load,
                Load,
                StackStore,
                StackStore,
                StackLoad,
                StackLoad,
                Return,
            ],
        ) => {
            a.movi(
                0,
                if name == "available_parallelism" {
                    -2
                } else {
                    0
                },
            );
        }
        (
            "stdout_write",
            [
                Jump,
                StackStore,
                Iconst,
                StackStore,
                StackLoad,
                StackLoad,
                Return,
            ],
        ) => {
            if inputs.len() != 3
                || d.value_type(inputs[2]) != types::I64
                || d.resolve_aliases(d.inst_args(inst[1])[0]) != inputs[2]
                || literal(2) != Some(0)
                || !matches!(d.insts[inst[1]],D::StackStore{offset,..} if i32::from(offset)==8)
                || d.inst_args(inst[6]) != [d.first_result(inst[4]), d.first_result(inst[5])]
            {
                return Err(invalid());
            }
            // Copy only the length. Never read the caller's bytes or issue SYS_WRITE.
            a.plocal(6, 0);
            a.pwrite(4, 6, 8);
            a.pread(0, 6, 8);
        }
        ("abort_internal" | "exit", [Jump, Trap]) if trap(2) => terminal(&mut a),
        ("sleep" | "instant_now", [.., Call, Trap])
            if trap(1) && ops.iter().filter(|&&op| op == Call).count() == 1 =>
        {
            terminal(&mut a)
        }
        _ => return Err(invalid()),
    }
    a.punframe();
    a.ret();
    typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        name,
        &[],
        params(name),
        &[],
    )
}

fn terminal(a: &mut Asm64) {
    a.movi(1, 101);
    a.movi(0, SYS_EXIT as i32);
    a.trap(0);
    a.bcc(Cond::Al, 0);
}
