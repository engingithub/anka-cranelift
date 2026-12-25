//! Allocation for one admitted straight-line shared borrow across a direct call.
use super::*;

/// The ABI move into R0:R1 is a use of the resident pair. The imported
/// function returns in R0 and clobbers both allocatable pointer pairs.
pub fn allocate_borrow(env: MachineEnv, target: u32) -> Result<impl regalloc2::Function, String> {
    let mut f = Function::new();
    let block = f.dfg.make_block();
    let mut pos = FuncCursor::new(&mut f);
    pos.insert_block(block);
    pos.ins().return_(&[]);
    let mut builder = protected::builder(&f, protected::flags(), env)?;
    let mut regs = VRegAllocator::<Inst>::with_capacity(3);
    let mut fresh = |ty| {
        regs.alloc(ty)
            .map_err(|e| format!("{e:?}"))?
            .only_reg()
            .ok_or_else(|| String::from("split borrow"))
    };
    let ptr = fresh(types::I8X16)?;
    let discarded = fresh(types::I64)?;
    let result = fresh(types::I64)?;
    // C03 emits VCode in reverse order.
    for inst in [
        Inst::AnkaReturn { src: result },
        Inst::AnkaDeref {
            rd: Writable::from_reg(result),
            src: ptr,
        },
        Inst::AnkaCall {
            rd: Writable::from_reg(discarded),
            target,
        },
        Inst::AnkaRead { src: ptr, pin: 6 },
        Inst::AnkaDef {
            rd: Writable::from_reg(ptr),
            pin: 6,
            local: 0,
            cursor: 0,
            byte: 0,
        },
    ] {
        builder.push(inst, RelSourceLoc::default());
    }
    builder.end_bb();
    Ok(builder.build(regs))
}
