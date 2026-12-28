//! Protected modules with typed scalar and pointer imports and CALL relocations.
#[path = "sum.rs"]
mod sum;
use super::*;
use anka::anka64::{ankald::AnkaldLinkedImage, ankald_bridge, aom::*};
use cranelift_codegen::isa::riscv64::anka::caller;
use regalloc2::{
    Allocation, Edit, Function as _, Inst, OperandConstraint, OperandKind, PReg, PRegSet, RegClass,
};

fn words(out: &mut Vec<u8>, fields: &[u64]) {
    out.extend(fields.iter().flat_map(|value| value.to_le_bytes()));
}

// AOM v6 uses a fixed symbol record for up to eight arguments.
fn symbol(
    out: &mut Vec<u8>,
    name: &str,
    binding: u64,
    result: u64,
    args: &[u64],
) -> Result<(), String> {
    if name.is_empty() || name.len() > 63 {
        return Err("invalid symbol length".into());
    }
    let start = out.len();
    words(out, &[name.len() as u64]);
    out.extend_from_slice(name.as_bytes());
    out.resize(start + 8 + 64, 0);
    let section = if binding == AOM_BINDING_EXPORT {
        AOM_SECTION_CODE
    } else {
        AOM_SECTION_UNDEFINED
    };
    words(
        out,
        &[
            binding,
            AOM_SYMBOL_FUNCTION,
            section,
            0,
            0,
            result,
            args.len() as u64,
        ],
    );
    words(out, args);
    out.resize(
        start + symbol_wire_size(args.len() as u64).map_err(|e| format!("{e:?}"))? as usize,
        0,
    );
    Ok(())
}

fn module(
    code: &[u8],
    frame: &Frame,
    export: &str,
    calls: &[(&str, u64)],
) -> Result<Vec<u8>, String> {
    typed_module(code, frame, export, calls, &[], &[])
}

fn typed_module(
    code: &[u8],
    frame: &Frame,
    export: &str,
    calls: &[(&str, u64)],
    export_args: &[u64],
    import_args: &[u64],
) -> Result<Vec<u8>, String> {
    typed_calls(
        code,
        frame,
        export,
        calls,
        export_args,
        |_| import_args,
        |_| 1,
    )
}

fn typed_calls<'a>(
    code: &[u8],
    frame: &Frame,
    export: &str,
    calls: &[(&str, u64)],
    export_args: &[u64],
    import_args: impl Fn(&str) -> &'a [u64],
    result: impl Fn(&str) -> u64,
) -> Result<Vec<u8>, String> {
    typed_with_refs(
        code,
        frame,
        export,
        calls,
        export_args,
        import_args,
        result,
        &[],
    )
}
// Function references in immutable method tables require declarations
// even without a CALL or PFUNC instruction in this function.
fn typed_with_refs<'a>(
    code: &[u8],
    frame: &Frame,
    export: &str,
    calls: &[(&str, u64)],
    export_args: &[u64],
    import_args: impl Fn(&str) -> &'a [u64],
    result: impl Fn(&str) -> u64,
    references: &[&str],
) -> Result<Vec<u8>, String> {
    let size = code.len() as u64;
    let metadata = frame.module_metadata(&[size])?;
    let rodata = (AOM_HEADER_SIZE + size).next_multiple_of(8);
    let symbols = rodata + metadata.len() as u64;
    // An import names a function, while each call site needs its own
    // relocation. Keep first-use order stable for the existing modules.
    let mut imports = Vec::new();
    let mut indices = Vec::with_capacity(calls.len());
    for &(name, _) in calls {
        let index = imports.iter().position(|&n| n == name).unwrap_or_else(|| {
            imports.push(name);
            imports.len() - 1
        });
        indices.push(index + 1);
    }
    for &name in references {
        if !imports.contains(&name) {
            imports.push(name)
        }
    }
    let count = calls.len() as u64;
    let symbol_count = 1 + imports.len() as u64;
    // TC144 extends each eight-word inline signature in place.
    let mut relocations = symbols;
    for n in std::iter::once(export_args.len()).chain(imports.iter().map(|s| import_args(s).len()))
    {
        relocations += symbol_wire_size(n as u64).map_err(|e| format!("{e:?}"))?;
    }
    let end = relocations + count * AOM_RELOCATION_SIZE;
    let mut out = AOM_MAGIC.to_vec();
    words(
        &mut out,
        &[
            AOM_VERSION,
            AOM_HEADER_SIZE,
            end,
            AOM_HEADER_SIZE,
            size,
            4,
            rodata,
            metadata.len() as u64,
            8,
            symbols,
            symbol_count,
            relocations,
            count,
        ],
    );
    out.extend_from_slice(code);
    out.resize(rodata as usize, 0);
    out.extend_from_slice(&metadata);
    symbol(
        &mut out,
        export,
        AOM_BINDING_EXPORT,
        result(export),
        export_args,
    )?;
    for &name in &imports {
        symbol(
            &mut out,
            name,
            AOM_BINDING_IMPORT,
            result(name),
            import_args(name),
        )?;
    }
    // PFUNC uses the same PC22 displacement as CALL but requires an
    // exact-entry function relocation, not a call-site contract.
    let relocation_kind = |offset: u64| -> Result<u64, String> {
        let at = usize::try_from(offset).map_err(|_| "invalid relocation site")?;
        let bytes = code
            .get(at..)
            .and_then(|b| b.get(..4))
            .ok_or("invalid relocation site")?;
        Ok(
            if u32::from_le_bytes(bytes.try_into().unwrap()) >> 26 == 47 {
                2
            } else {
                AOM_RELOC_CALL_PC22
            },
        )
    };
    for (i, &(_, offset)) in calls.iter().enumerate() {
        words(
            &mut out,
            &[
                AOM_SECTION_CODE,
                offset,
                4,
                relocation_kind(offset)?,
                indices[i] as u64,
                0,
            ],
        );
    }
    let parsed = AomModule::parse(&out).map_err(|e| format!("AOM parse: {e:?}"))?;
    if parsed.code != code
        || parsed.rodata != metadata
        || parsed.symbols.len() != symbol_count as usize
        || parsed.symbols[0].name != export
        || !parsed.symbols[0].is_export()
        || parsed.symbols.iter().any(|s| {
            s.kind != AOM_SYMBOL_FUNCTION
                || s.value != 0
                || s.return_type != result(&s.name)
                || s.parameter_types
                    != if s.is_export() {
                        export_args
                    } else {
                        import_args(&s.name)
                    }
        })
        || parsed.relocations.len() != count as usize
    {
        return Err("AOM round trip mismatch".into());
    }
    for (i, &(name, offset)) in calls.iter().enumerate() {
        let import = &parsed.symbols[indices[i]];
        let r = &parsed.relocations[i];
        if !import.is_import()
            || import.name != name
            || r.kind != relocation_kind(offset)?
            || r.offset != offset
            || r.symbol_index != indices[i] as u64
            || r.addend != 0
        {
            return Err("AOM import or relocation mismatch".into());
        }
    }
    Ok(out)
}

fn execute_linked(
    guest: &Guest,
    frame: &Frame,
    image: &AnkaldLinkedImage,
) -> Result<ResultBytes, String> {
    let size = guest.code.len();
    let lit = size.next_multiple_of(8);
    let metadata = frame.metadata(size as u64)?;
    if image.entry != 0
        || image.code_size != size as u64
        || image.lit_start != lit as u64
        || image.bytes.len() != lit + metadata.len()
        || image.bytes[..size] != guest.code
        || image.bytes[size..lit].iter().any(|&b| b != 0)
        || image.bytes[lit..] != metadata
    {
        return Err("linked code, entry or frame manifest changed".into());
    }
    // Boot the linker's actual backing bytes, including alignment and the
    // merged call table. No host reconstruction or relocation.
    let mut k = boot_linked(frame.stack_top(), image)?;
    let core = &mut k.processes[0].core;
    let result = step_guest(guest, frame.layout, true, core, &mut k.fabric)?;
    // The last initialization leaves C's byte in the integer return register.
    if core.r[R0 as usize] != result.c {
        return Err("main return value changed".into());
    }
    Ok(result)
}

fn boot_linked(top: u64, image: &AnkaldLinkedImage) -> Result<Kernel, String> {
    let (fabric, obj) = seal_image(&image.bytes)?;
    let mut k = Kernel::new(fabric);
    ankald_bridge::bind_entry(&mut k, obj, image)?;
    boot_sealed(
        k,
        BootImage {
            obj,
            code_offset: 0,
            code_size: image.code_size,
            lit_start: image.lit_start,
            entry: 0,
        },
        top,
    )
}

fn direct_leaf(leaf: &crate::probe::Leaf) -> Result<(Guest, ResultBytes), String> {
    let crate::probe::Leaf {
        frame,
        out,
        steps,
        bytes,
        program,
        ops,
    } = leaf;
    let expected = compare_ops(frame, out, steps, bytes, *program, ops)?;
    Ok((emit_ops(*program, ops, out, steps, bytes)?, expected))
}

pub(crate) fn check(first: &crate::probe::Leaf, second: &crate::probe::Leaf) -> Result<(), String> {
    let frame = &first.frame;
    let (guest, expected) = direct_leaf(first)?;
    let linker = ankald_bridge::bootstrap()?;
    let object = module(&guest.code, frame, "main", &[])?;
    let image = ankald_bridge::link(&linker, &object)?;
    println!("PASS: malformed frame, missing main and altered linked PFRAME rejected");
    let actual = execute_linked(&guest, frame, &image)?;
    if actual != expected {
        return Err(format!("direct {expected:?}, linked {actual:?}"));
    }
    std::fs::write("main.aom", &object).map_err(|e| e.to_string())?;
    println!(
        "PASS: AOM v{AOM_VERSION} main ({} bytes), protected manifest v{}, ankald ({} code bytes, {} image bytes), direct and linked agree: {actual:?}, R0={}",
        object.len(),
        crate::plan::MANIFEST_VERSION,
        image.code_size,
        image.bytes.len(),
        actual.c
    );
    check_pair(&linker, frame, &guest, &expected)?;
    let (other, result) = direct_leaf(second)?;
    sum::check(&linker, frame, [&guest, &other], [expected, result])
}

const TARGET: &str = "read_abba";

fn reference_caller(frame: &Frame, stale: Option<u8>) -> Result<Vec<u8>, String> {
    let mut asm = Asm64::new();
    asm.pframe(0);
    let site = asm.here() as u64 * 4;
    asm.call(0);
    if let Some(reg) = stale {
        asm.pread(R1, reg, 1);
    } else {
        asm.addi(R0, R0, 1);
    }
    asm.punframe();
    asm.ret();
    module(&asm.to_bytes(), frame, "main", &[(TARGET, site)])
}

fn advance(core: &mut Anka64Core, fabric: &mut Fabric, next: u64) -> Result<(), String> {
    let pc = core.pc;
    let result = core.step(fabric);
    if !matches!(result, StepResult::Continue) || core.pc != next {
        return Err(format!(
            "step at {pc:#x}: {result:?}, PC {:#x}, expected {next:#x}",
            core.pc
        ));
    }
    Ok(())
}

fn execute_pair(
    frame: &Frame,
    guest: &Guest,
    expected: &ResultBytes,
    image: &AnkaldLinkedImage,
    caller_len: u64,
    reverse: bool,
    stale: bool,
) -> Result<(), String> {
    use anka::anka64::{
        desc::Sem,
        isa::{decode, SP},
        state::FaultReason,
    };
    let child_len = guest.code.len() as u64;
    let (main, child, split) = if reverse {
        (child_len, 0, child_len)
    } else {
        (0, caller_len, caller_len)
    };
    let total = caller_len + child_len;
    let lit = total.next_multiple_of(8);
    let manifest = frame.frame_metadata(&[split, total])?;
    if image.entry != main
        || image.code_size != total
        || image.lit_start != lit
        || image.bytes.get(lit as usize..) != Some(manifest.as_slice())
    {
        return Err("linked pair entry or merged frames differ".into());
    }
    let call_pc = main + 4;
    let word = |pc: u64| {
        u32::from_le_bytes(
            image.bytes[pc as usize..pc as usize + 4]
                .try_into()
                .unwrap(),
        )
    };
    let call = decode(word(call_pc));
    if call.desc.semantics != Sem::Call
        || call_pc as i64 + 4 * call.imm != child as i64
        || (0..total)
            .step_by(4)
            .any(|pc| decode(word(pc)).desc.semantics == Sem::Nop)
    {
        return Err("bad CALL relocation or unexpected NOP".into());
    }
    let top = frame
        .stack_top()
        .checked_add(frame.size_bytes())
        .ok_or("nested stack overflow")?;
    let mut k = boot_linked(top, image)?;
    let core = &mut k.processes[0].core;
    let fabric = &mut k.fabric;
    if core.pc != main {
        return Err("boot missed linked main".into());
    }
    advance(core, fabric, call_pc)?;
    advance(core, fabric, child)?;
    if core.frame_observation().map(|s| s.1) != Some(1) || core.r[SP as usize] != frame.stack_top()
    {
        return Err("missing caller frame".into());
    }
    let result = step_guest(guest, frame.layout, true, core, fabric)?;
    if &result != expected || core.r[R0 as usize] != expected.c {
        return Err("linked callee differs from direct execution".into());
    }
    let a = guest.a as usize;
    let escaped = [core.r[a], core.r[a + 1]];
    let resume = call_pc + 4;
    advance(core, fabric, resume)?;
    let state = core.frame_observation().ok_or("missing return frame")?;
    if state.1 != 1 || core.r[SP as usize] != frame.stack_top() || core.r[R0 as usize] != expected.c
    {
        return Err("RET failed to restore caller or preserve result".into());
    }
    if stale {
        if escaped[0] == 0
            || escaped != [core.r[a], core.r[a + 1]]
            || state.0 & (1 << (guest.a / 2)) == 0
        {
            return Err("callee pointer did not survive RET intact".into());
        }
        let before = core.r;
        let result = core.step(fabric);
        let expected_fault = matches!(&result, StepResult::Fault(f)
            if f.pc == Some(resume) && f.reason == FaultReason::ControlFlowViolation);
        if !expected_fault
            || core.pc != resume
            || core.r != before
            || core.frame_observation() != Some(state)
        {
            return Err(format!(
                "retired pointer did not fault atomically: {result:?}"
            ));
        }
        return Ok(());
    }
    advance(core, fabric, resume + 4)?;
    advance(core, fabric, main + caller_len - 4)?;
    if core.r[R0 as usize] != expected.c + 1
        || core.r[SP as usize] != top
        || core.frame_observation().map(|s| s.1) != Some(0)
    {
        return Err("wrong main result or caller frame still active".into());
    }
    println!(
        "PASS: CALL at {call_pc} reached {child}, RET resumed at {resume}, R0={} -> {}, depth 0",
        expected.c,
        expected.c + 1
    );
    Ok(())
}

fn check_pair(
    linker: &[u8],
    frame: &Frame,
    guest: &Guest,
    expected: &ResultBytes,
) -> Result<(), String> {
    let callee = module(&guest.code, frame, TARGET, &[])?;
    let reference = reference_caller(frame, None)?;
    let main = compiled_caller(frame, TARGET, 1)?;
    if main != reference {
        return Err("CLIF caller differs from Asm64 reference".into());
    }
    caller_checks(frame)?;
    println!("PASS: CLIF caller matches Asm64, alternate import and ADDI checked, scalar and pair saved across CALL");
    ankald_bridge::check_import(linker, &main, &callee)?;
    let probe = reference_caller(frame, Some(guest.a))?;
    for (object, stale) in [(&main, false), (&probe, true)] {
        let size = AomModule::parse(object)
            .map_err(|e| format!("{e:?}"))?
            .header
            .code_size;
        for reverse in [false, true] {
            let image = if reverse {
                ankald_bridge::link_pair(linker, &callee, object)?
            } else {
                ankald_bridge::link_pair(linker, object, &callee)?
            };
            execute_pair(frame, guest, expected, &image, size, reverse, stale)?;
        }
    }
    println!("PASS: stale callee reads faulted in both orders, redirected CALL, invalid placeholder, unresolved, duplicate and mismatched symbols rejected");
    for (name, bytes) in [("caller.aom", main), ("callee.aom", callee)] {
        std::fs::write(name, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// The only admitted signature is int(void). The call defines R0, so add and
// return use that lane directly without an argument shuffle or padding.
fn call_clobbers() -> PRegSet {
    let mut clobbers = PRegSet::empty();
    for n in 1..=5 {
        clobbers.add(PReg::new(n, RegClass::Int));
    }
    clobbers.add(crate::LOW);
    clobbers.add(crate::HIGH);
    clobbers
}

fn compiled_caller(frame: &Frame, name: &str, delta: i64) -> Result<Vec<u8>, String> {
    let capture = caller::lower(crate::machine(), name, delta)?;
    let (f, ops) = capture.decode()?;
    let r0 = PReg::new(0, RegClass::Int);
    let mut ctx = regalloc2::Ctx::default();
    let out = crate::allocate_in(f, &mut ctx)?;
    if !out.edits.is_empty() || out.num_spillslots != 0 || !f.is_ret(Inst::new(2)) {
        return Err("unexpected scalar caller schedule".into());
    }
    use caller::ScalarOp;
    use OperandKind::{Def, Use};
    let mut asm = Asm64::new();
    asm.pframe(0);
    let mut call = None;
    for (i, op) in ops.into_iter().enumerate() {
        let at = Inst::new(i);
        let (kinds, expected): (&[_], _) = match op {
            ScalarOp::CallInt0(_) => (&[Def], call_clobbers()),
            ScalarOp::Add => return Err("unexpected two-call operation".into()),
            ScalarOp::AddImm(_) => (&[Use, Def], PRegSet::empty()),
            ScalarOp::Return => (&[Use], PRegSet::empty()),
        };
        let regs = out.inst_allocs(at);
        if f.inst_clobbers(at) != expected
            || !f
                .inst_operands(at)
                .iter()
                .map(|o| (o.kind(), o.constraint()))
                .eq(kinds.iter().map(|&k| (k, OperandConstraint::FixedReg(r0))))
            || regs.len() != kinds.len()
            || regs.iter().any(|a| *a != Allocation::reg(r0))
        {
            return Err(format!("caller ABI mismatch at {i}"));
        }
        let reg = |j: usize| regs[j].as_reg().unwrap().hw_enc() as u8;
        match op {
            ScalarOp::CallInt0(import) => {
                call = Some((import, asm.here() as u64 * 4));
                asm.call(0);
            }
            ScalarOp::Add => unreachable!(),
            ScalarOp::AddImm(imm) => asm.addi(reg(1), reg(0), imm),
            ScalarOp::Return => {
                asm.punframe();
                asm.ret();
            }
        }
    }
    module(&asm.to_bytes(), frame, "main", call.as_slice())
}

fn caller_checks(frame: &Frame) -> Result<(), String> {
    caller::controls(crate::machine())?;
    let alternate = compiled_caller(frame, "alternate", -3)?;
    let parsed = AomModule::parse(&alternate).map_err(|e| format!("{e:?}"))?;
    let word = u32::from_le_bytes(parsed.code[8..12].try_into().unwrap());
    if parsed.symbols[1].name != "alternate" || anka::anka64::isa::decode(word).imm != -3 {
        return Err("caller did not follow CLIF import and immediate".into());
    }
    let f = caller::live_across(crate::machine())?;
    let mut ctx = regalloc2::Ctx::default();
    let out = crate::allocate_in(&f, &mut ctx)?;
    let call = Inst::new(2);
    for class in [RegClass::Int, RegClass::Vector] {
        let saved = out
            .edits
            .iter()
            .find_map(|(at, Edit::Move { from, to })| {
                (*at <= regalloc2::ProgPoint::before(call)
                    && from.as_reg().is_some_and(|r| r.class() == class)
                    && to.is_stack())
                .then_some(*to)
            })
            .ok_or_else(|| format!("missing {class:?} spill before call"))?;
        if !out.edits.iter().any(|(at, Edit::Move { from, to })| {
            *at >= regalloc2::ProgPoint::after(call)
                && *from == saved
                && to.as_reg().is_some_and(|r| r.class() == class)
        }) {
            return Err(format!(
                "missing {class:?} reload from {saved:?} after call"
            ));
        }
    }
    Ok(())
}
