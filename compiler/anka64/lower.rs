//! Validate the direct Anka write binding before using the protected emitter.
use super::stdout;
use cranelift_codegen::{
    ir::{types, ExternalName, Function, InstructionData as D, Opcode as O},
    settings, verify_function,
};

pub fn emit_write(f: &Function, write_id: u32) -> Result<Vec<u8>, String> {
    verify_function(f, &settings::Flags::new(settings::builder())).map_err(|e| e.to_string())?;
    let d = &f.dfg;
    let invalid = || "expected direct SYS_WRITE of the original byte slice".to_string();
    let [entry, body, end] = f.layout.blocks().collect::<Vec<_>>()[..] else {
        return Err(invalid());
    };
    let ops = |b| {
        f.layout
            .block_insts(b)
            .filter(|&i| d.insts[i].opcode() != O::Nop)
            .collect::<Vec<_>>()
    };
    let [j] = ops(entry)[..] else {
        return Err(invalid());
    };
    let [c, s0, s1, k] = ops(body)[..] else {
        return Err(invalid());
    };
    let [l0, l1, r] = ops(end)[..] else {
        return Err(invalid());
    };
    let [_, ptr, len] = d.block_params(entry)[..] else {
        return Err(invalid());
    };
    let D::Call {
        opcode: O::Call,
        func_ref,
        ..
    } = d.insts[c]
    else {
        return Err(invalid());
    };
    let ExternalName::User(key) = d.ext_funcs[func_ref].name else {
        return Err(invalid());
    };
    let target = &f.params.user_named_funcs()[key];
    let [data, count] = d.inst_args(c)[..] else {
        return Err(invalid());
    };
    let [tag, value] = d.inst_results(c)[..] else {
        return Err(invalid());
    };
    let jumps =
        |i, b| matches!(d.insts[i],D::Jump{destination,..} if destination.block(&d.value_lists)==b);
    if !jumps(j, body)
        || !jumps(k, end)
        || target.namespace != 0
        || target.index != write_id
        || d.resolve_aliases(data) != ptr
        || d.resolve_aliases(count) != len
        || [ptr, len, tag, value]
            .iter()
            .any(|&v| d.value_type(v) != types::I64)
        || d.insts[r].opcode() != O::Return
        || d.inst_args(r) != [d.first_result(l0), d.first_result(l1)]
    {
        return Err(invalid());
    }
    for (store, load, result, off) in [(s0, l0, tag, 0), (s1, l1, value, 8)] {
        let D::StackStore {
            stack_slot,
            offset,
            arg,
            ..
        } = d.insts[store]
        else {
            return Err(invalid());
        };
        if arg != result
            || i32::from(offset) != off
            || !matches!(d.insts[load],D::StackLoad{stack_slot:slot,offset:o,..} if slot==stack_slot && o==offset)
        {
            return Err(invalid());
        }
    }
    stdout::emit_sys_write()
}
