//! Bounded fusion of Xous stdout's single chunk and synchronous lend.
//! The hook separately pins source and checks the typed Rust method.
use super::{typed_module, Frame};
use anka::anka64::{
    isa::{Asm64, Cond, R0, R1, R4, R5},
    os::SYS_WRITE,
};
use cranelift_codegen::{
    ir::{types, ExternalName, Function, InstructionData as D, Opcode as O, ValueDef},
    settings, verify_function,
};

pub const NAME: &str = "stdout_write";
// Scalar receiver token (no host address), aligned byte pointer and length.
pub const PARAMS: &[u64] = &[1, 1002, 1];

fn admit(f: &Function, server: u32, lend: u32) -> Option<()> {
    let d = &f.dfg;
    let entry = f.layout.entry_block()?;
    let [_, data, len] = d.block_params(entry)[..] else {
        return None;
    };
    if f.signature.returns.len() != 2
        || f.signature
            .params
            .iter()
            .chain(&f.signature.returns)
            .any(|p| p.value_type != types::I64)
    {
        return None;
    }
    let insts = f
        .layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b))
        .collect::<Vec<_>>();
    let calls = insts
        .iter()
        .copied()
        .filter(|&i| d.insts[i].opcode() == O::Call)
        .collect::<Vec<_>>();
    let [_, _, log, chunks, _, next, iter, zip, _, _, _, into, send, _] = calls[..] else {
        return None;
    };
    let target = |i| {
        let D::Call { func_ref, .. } = d.insts[i] else {
            return None;
        };
        let ExternalName::User(name) = d.ext_funcs[func_ref].name else {
            return None;
        };
        let n = &f.params.user_named_funcs()[name];
        (n.namespace == 0).then_some(n.index)
    };
    let origin = |v| d.resolve_aliases(v);
    let def = |v| match d.value_def(origin(v)) {
        ValueDef::Result(i, _) => Some(i),
        _ => None,
    };
    let literal = |v| match d.insts[def(v)?] {
        D::UnaryImm {
            opcode: O::Iconst,
            imm,
        } => Some(imm.bits()),
        _ => None,
    };
    let [_, ptr, count, size, _] = d.inst_args(chunks) else {
        return None;
    };
    let [_, _, channel, buffer, capacity, offset, used] = d.inst_args(send) else {
        return None;
    };
    let [_, _, _, chunk_ptr, chunk_len] = d.inst_args(zip) else {
        return None;
    };
    let [dest, space] = d.inst_args(iter) else {
        return None;
    };
    if target(log)? != server
        || target(send)? != lend
        || origin(*ptr) != data
        || origin(*count) != len
        || literal(*size)? != 4096
        || literal(*capacity)? != 4096
        || literal(*offset)? != 0
        || dest != buffer
        || literal(*space)? != 4096
        || origin(*used) != origin(*chunk_len)
        || origin(*channel) != d.first_result(into)
    {
        return None;
    }
    // The zip input and lend count come from the same next() slice.
    let saved = |v| match d.insts[def(v)?] {
        D::StackLoad {
            stack_slot, offset, ..
        } => Some((stack_slot, i32::from(offset))),
        _ => None,
    };
    let [next_data, next_len] = d.inst_results(next) else {
        return None;
    };
    for (value, field, expected) in [(*chunk_ptr, 0, *next_data), (*chunk_len, 8, *next_len)] {
        let (slot, off) = saved(value)?;
        let stored = insts.iter().any(|&i| match d.insts[i] {
            D::StackStore {
                stack_slot,
                offset,
                arg,
                ..
            } => stack_slot == slot && i32::from(offset) == off && arg == expected,
            _ => false,
        });
        if off != field || !stored {
            return None;
        }
    }
    let [op] = d.inst_args(into) else { return None };
    let (slot, off) = saved(*op)?;
    let mut writes = insts.iter().filter_map(|&i| match d.insts[i] {
        D::StackStore {
            stack_slot,
            offset,
            arg,
            ..
        } if stack_slot == slot && i32::from(offset) == off => Some(arg),
        _ => None,
    });
    if literal(writes.next()?)? != 1 || writes.next().is_some() {
        return None;
    }
    Some(())
}

pub fn emit_stdout(f: &Function, server: u32, lend: u32) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    admit(f, server, lend).ok_or("unsupported stdout slice or lend operation")?;
    emit_sys_write()
}

pub(super) fn emit_sys_write() -> Result<Vec<u8>, String> {
    let mut a = Asm64::new();
    a.pframe(0);
    a.movi(R0, 0);
    a.cmpi(R4, 0);
    a.bcc(Cond::Eq, 5);
    a.movi(R0, SYS_WRITE as i32);
    a.movi(R1, 0);
    a.movi(R5, 0);
    a.trap(0);
    a.punframe();
    a.ret();
    typed_module(&a.to_bytes(), &Frame::fixture(), NAME, &[], PARAMS, &[])
}
