//! Execute the original operations around the verified edit words.
use crate::{
    operations::{Operation, Program, Read},
    plan::{Frame, Layout, Step},
    Output,
};
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::{Asm64, R0, R1, R12, R2, R3, R4, R5, R6, R8},
    os::{BootImage, BootInfo, Kernel},
    state::{ObjectId, ObjectKind},
};

#[path = "../protection/fault.rs"]
pub(super) mod fault;
#[path = "../protection/retirement.rs"]
pub(super) mod retirement;

const STACK_SIZE: u64 = 0x1000;

struct Guest {
    data: Data,
    code: Vec<u8>,
    a: u8,
    c: u8,
    // Instruction offsets at which the original tagged values are captured.
    defined_a: (usize, u8),
    defined_c: (usize, u8),
    reads: Vec<(usize, u8, Read)>,
    use_bc: Option<(usize, u8, u8)>,
    defined_b: Option<(usize, u8)>,
}

// Per definition: frame local, cursor, byte.
pub(super) use crate::operations::Data;

pub(super) fn defaults(layout: Layout) -> Data {
    match layout {
        Layout::Shared => [[0, 3, 42], [0, 4, 17], [0, 5, 73]],
        Layout::Independent => [[0, 3, 42], [2, 3, 17], [3, 3, 73]],
    }
}

fn define(asm: &mut Asm64, pair: u8, [local, cursor, byte]: [u8; 3]) -> usize {
    asm.plocal(pair, local.into());
    asm.movi(R0, cursor.into());
    asm.padd(pair, pair, R0);
    asm.movi(R0, byte.into());
    asm.pwrite(R0, pair, 1);
    asm.here() as usize
}

fn finish(
    data: Data,
    mut asm: Asm64,
    a: u8,
    c: u8,
    defined_a: (usize, u8),
    defined_c: (usize, u8),
) -> Guest {
    asm.pread(R12, a, 1);
    asm.pread(R5, c, 1);
    asm.punframe();
    asm.ret();
    Guest {
        data,
        code: asm.to_bytes(),
        a,
        c,
        defined_a,
        defined_c,
        reads: Vec::new(),
        use_bc: None,
        defined_b: None,
    }
}

#[cfg(test)]
fn reference(layout: Layout) -> Guest {
    direct(Program::baseline(defaults(layout)))
}

fn direct(source: Program) -> Guest {
    let data = source.data;
    let [a, b, c] = data;
    let mut asm = Asm64::new();
    asm.pframe(0);
    let defined_a = define(&mut asm, R6, a);
    let mut reads = Vec::new();
    let defined_b = (!source.reads.is_empty()).then(|| (define(&mut asm, R8, b), R8));
    for &read in source.reads {
        let reg = match read {
            Read::A => R6,
            Read::B => R8,
        };
        reads.push((asm.here() as usize, reg, read));
        asm.pread(R4, reg, 1);
    }
    let defined_c = define(&mut asm, R8, c);
    let mut guest = finish(data, asm, R6, R8, (defined_a, R6), (defined_c, R8));
    guest.defined_b = defined_b;
    guest.reads = reads;
    guest
}

#[cfg(test)]
fn allocated(layout: Layout, out: &Output, plan: &[Step], bytes: &[u8]) -> Result<Guest, String> {
    emit(defaults(layout), out, plan, bytes)
}

#[cfg(test)]
fn emit(data: Data, out: &Output, plan: &[Step], bytes: &[u8]) -> Result<Guest, String> {
    let program = Program::baseline(data);
    emit_ops(program, &program.operations(), out, plan, bytes)
}

fn emit_ops(
    source: Program,
    ops: &[Operation],
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
) -> Result<Guest, String> {
    use Operation::*;
    // Validate the whole stream before creating the assembler, including
    // missing or trailing steps that an early return would otherwise hide.
    if ops != source.operations() {
        return Err("operation stream differs from source".into());
    }
    let indices = plan.iter().filter_map(|s| match s {
        Step::Original(i) => Some(i.index()),
        _ => None,
    });
    if !indices.eq(0..ops.len())
        || !matches!(plan.last(), Some(Step::Original(_)))
        || out.inst_alloc_offsets.len() != ops.len()
    {
        return Err("out-of-order guest operation".into());
    }
    for (i, op) in ops.iter().enumerate() {
        let regs = out.inst_allocs(regalloc2::Inst::new(i));
        let n = if matches!(op, ObserveBC | ReturnAC) {
            2
        } else {
            1
        };
        if regs.len() != n
            || regs
                .iter()
                .any(|r| !matches!(r.as_reg(), Some(crate::LOW | crate::HIGH)))
        {
            return Err("invalid guest operand assignment".into());
        }
    }
    crate::encoding::verify(plan, bytes)?;
    let mut words = bytes.as_chunks::<4>().0.iter();
    let mut asm = Asm64::new();
    asm.pframe(0);
    let mut reads = Vec::new();
    let mut defined_a = (0, 0);
    let mut defined_c = (0, 0);
    let mut use_bc = None;
    let mut defined_b = None;
    for step in plan {
        let Step::Original(inst) = step else {
            asm.words_mut()
                .push(u32::from_le_bytes(*words.next().ok_or("missing edit")?));
            continue;
        };
        let regs = out.inst_allocs(*inst);
        let pair = |i: usize| regs[i].as_reg().expect("audited register").hw_enc() as u8;
        match ops[inst.index()] {
            DefineA(a) => defined_a = (define(&mut asm, pair(0), a), pair(0)),
            ReadA if defined_b.is_none() => asm.pread(R1, pair(0), 1),
            op @ (ReadA | ReadB) => {
                let role = if op == ReadA { Read::A } else { Read::B };
                reads.push((asm.here() as usize, pair(0), role));
                asm.pread(R4, pair(0), 1);
            }
            DefineB(b) => {
                defined_b = Some((define(&mut asm, pair(0), b), pair(0)));
            }
            DefineC(c) => defined_c = (define(&mut asm, pair(0), c), pair(0)),
            ObserveBC => {
                use_bc = Some((asm.here() as usize, pair(0), pair(1)));
                asm.pread(R2, pair(0), 1);
                asm.pread(R3, pair(1), 1);
            }
            ReturnAC => {
                let mut guest = finish(source.data, asm, pair(0), pair(1), defined_a, defined_c);
                guest.reads = reads;
                guest.use_bc = use_bc;
                guest.defined_b = defined_b;
                return Ok(guest);
            }
        }
    }
    Err("incomplete pressure fixture".into())
}

fn seal(code: &[u8], metadata: &[u8]) -> Result<(Fabric, ObjectId, u64), String> {
    let mut image = code.to_vec();
    image.resize(image.len().next_multiple_of(8), 0);
    let lit_start = image.len() as u64;
    image.extend_from_slice(metadata);
    let (fabric, obj) = seal_image(&image)?;
    Ok((fabric, obj, lit_start))
}

fn seal_image(image: &[u8]) -> Result<(Fabric, ObjectId), String> {
    let mut fabric = Fabric::new(0x200000);
    let obj = fabric.alloc_object("C02", image.len() as u64, ObjectKind::Memory);
    if !fabric.place_object(obj, 0)
        || !fabric.initialize_object(obj, 0, image)
        || !fabric.seal_object(obj)
    {
        return Err("could not seal fixture".into());
    }
    Ok((fabric, obj))
}

fn boot(guest: &Guest, frame: &Frame) -> Result<Kernel, String> {
    boot_image(
        &guest.code,
        &frame.metadata(guest.code.len() as u64)?,
        frame.stack_top(),
    )
}

fn boot_image(code: &[u8], metadata: &[u8], top: u64) -> Result<Kernel, String> {
    let size = code.len() as u64;
    let (fabric, obj, lit_start) = seal(code, metadata)?;
    boot_sealed(
        Kernel::new(fabric),
        BootImage {
            obj,
            code_offset: 0,
            code_size: size,
            entry: 0,
            lit_start,
        },
        top,
    )
}

fn boot_sealed(mut k: Kernel, image: BootImage, top: u64) -> Result<Kernel, String> {
    k.boot(&BootInfo {
        image,
        grants: vec![],
        maps: vec![],
        code_vaddr: 0,
        stack_vaddr: top.checked_sub(STACK_SIZE).ok_or("invalid stack top")?,
        stack_size: STACK_SIZE,
        trap_vaddr: 0x10000,
    })
    .map_err(|e| format!("boot: {e:?}"))?;
    if k.processes.len() != 1
        || k.processes[0].exited()
        || k.processes[0].core.frame_observation() != Some((0, 0))
    {
        return Err("protected image admission failed".into());
    }
    Ok(k)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ResultBytes {
    pub(super) a: u64,
    pub(super) c: u64,
}

fn execute(guest: &Guest, frame: &Frame, pressure: bool) -> Result<ResultBytes, String> {
    let mut k = boot(guest, frame)?;
    step_guest(
        guest,
        frame.layout,
        pressure,
        &mut k.processes[0].core,
        &mut k.fabric,
    )
}

fn step_guest(
    guest: &Guest,
    layout: Layout,
    pressure: bool,
    core: &mut Anka64Core,
    fabric: &mut Fabric,
) -> Result<ResultBytes, String> {
    walk_guest(guest, layout, pressure, core, fabric, None)?
        .ok_or_else(|| "unexpected injected fault".into())
}

// A successful injection stops the walk immediately, without return bytes.
fn walk_guest(
    guest: &Guest,
    layout: Layout,
    pressure: bool,
    core: &mut Anka64Core,
    fabric: &mut Fabric,
    fault: Option<&fault::Injection>,
) -> Result<Option<ResultBytes>, String> {
    let [[_, ca, va], [_, cb, vb], [_, cc, vc]] = guest.data;
    let mut a = None;
    let mut b = None;
    let mut c = None;
    let mut pending = guest.reads.iter().copied().peekable();
    let mut result_at = None;
    let count = guest.code.len() / 4;
    // A linked callee can start at a nonzero PC inside an active caller.
    // Stop after PUNFRAME so the caller harness can check RET separately.
    let entry = core.pc;
    let (_, outer_depth) = core
        .frame_observation()
        .ok_or("missing entry frame state")?;
    for i in 0..count - 1 {
        let pc = core.pc;
        if pc != entry + i as u64 * 4 {
            return Err(format!("unexpected PC {pc:#x}"));
        }
        let pair = |r: u8| [core.r[r as usize], core.r[r as usize + 1]];
        if i == guest.defined_a.0 {
            a = Some(pair(guest.defined_a.1));
        }
        let tagged = |r: u8| {
            core.frame_observation()
                .is_some_and(|(tags, _)| tags & (1 << (r / 2)) != 0)
        };
        if let Some((at, reg)) = guest.defined_b {
            if i == at {
                if !tagged(reg) {
                    return Err("untagged B definition".into());
                }
                b = Some(pair(reg));
            }
        }
        // Check the previous read before the next instruction can overwrite R4.
        if let Some((at, byte)) = result_at.take() {
            if i != at || core.r[R4 as usize] != byte {
                return Err("ordered read mismatch".into());
            }
        }
        if let Some((at, reg, role)) = pending.next_if(|&(at, _, _)| at == i) {
            let snapshot = match role {
                Read::A => a,
                Read::B => b,
            };
            if snapshot != Some(pair(reg)) || !tagged(reg) {
                return Err("invalid ordered read source".into());
            }
            let mut expected = Asm64::new();
            expected.pread(R4, reg, 1);
            if guest.code[at * 4..at * 4 + 4] != expected.to_bytes() {
                return Err("missing ordered read".into());
            }
            if let Some(target) = fault.filter(|target| target.at == i) {
                target.check(core, fabric, reg)?;
                return Ok(None);
            }
            result_at = Some((at + 1, u64::from(guest.data[role.slot()][2])));
        }
        if i == guest.defined_c.0 {
            let [ha, pa] = a.ok_or("missing A snapshot")?;
            let [hc, cursor_c] = pair(guest.defined_c.1);
            if ha == 0 || hc == 0 || pa != u64::from(ca) {
                return Err("invalid A or C snapshot".into());
            }
            let [hb, pb] = b.unwrap_or_default();
            let valid = cursor_c == u64::from(cc)
                && (!pressure || pb == u64::from(cb))
                && match layout {
                    Layout::Shared => ha == hc && (!pressure || hb == ha),
                    Layout::Independent => {
                        ha != hc && (!pressure || (hb != 0 && hb != ha && hb != hc))
                    }
                };
            if !valid {
                return Err("unexpected descriptor identities or cursors".into());
            }
            c = Some(pair(guest.defined_c.1));
        }
        if let Some((at, rb, rc)) = guest.use_bc {
            if i == at {
                if b != Some(pair(rb)) || !tagged(rb) {
                    return Err("B identity or tag changed before use".into());
                }
                if c != Some(pair(rc)) || !tagged(rc) {
                    return Err("C identity or tag changed before use".into());
                }
            }
        }
        if i == count - 2 {
            let (tags, depth) = core.frame_observation().ok_or("missing frame state")?;
            let mask = (1 << (guest.a / 2)) | (1 << (guest.c / 2));
            if guest.a == guest.c || depth != outer_depth + 1 || tags & mask != mask {
                return Err("missing live pair, frame or tag".into());
            }
            if a != Some(pair(guest.a)) || c != Some(pair(guest.c)) {
                return Err(format!(
                    "live pointer identity mismatch after reads A={}, C={}",
                    core.r[R12 as usize], core.r[R5 as usize]
                ));
            }
            if pressure && core.r[1..4] != [va, vb, vc].map(u64::from) {
                return Err("intermediate pointer read mismatch".into());
            }
        }
        if let result @ (StepResult::Halted | StepResult::Fault(_)) = core.step(fabric) {
            return Err(format!("guest at {pc:#x}: {result:?}"));
        }
    }
    if pending.next().is_some() || result_at.is_some() {
        return Err("incomplete read trace".into());
    }
    if core.pc != entry + (count - 1) as u64 * 4
        || !matches!(core.frame_observation(), Some((_, depth)) if depth == outer_depth)
    {
        return Err("frame still active".into());
    }
    Ok(Some(ResultBytes {
        a: core.r[R12 as usize],
        c: core.r[R5 as usize],
    }))
}

pub(super) fn compare(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
) -> Result<ResultBytes, String> {
    let data = defaults(frame.layout);
    let program = Program::baseline(data);
    compare_ops(frame, out, plan, bytes, program, &program.operations())
}

// Check the actual instruction operands against the source. Exchanging two
// locals can leave handles distinct and read back every expected byte.
fn check_definitions(guest: &Guest, source: Data) -> Result<(), String> {
    use anka::anka64::{desc::Sem, isa::decode};
    let words = guest.code.as_chunks::<4>().0;
    let sites = [
        guest.defined_a,
        guest.defined_b.ok_or("missing B")?,
        guest.defined_c,
    ];
    for ((end, reg), [local, cursor, byte]) in sites.into_iter().zip(source) {
        let at = |index| decode(u32::from_le_bytes(words[index]));
        let addr = at(end - 5);
        if addr.desc.semantics != Sem::PointerLocal
            || addr.rd != reg
            || [addr.imm, at(end - 4).imm, at(end - 2).imm] != [local, cursor, byte].map(i64::from)
        {
            return Err(format!(
                "emitted definition differs from source at word {end}"
            ));
        }
    }
    Ok(())
}

pub(super) fn compare_ops(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
    program: Program,
    ops: &[Operation],
) -> Result<ResultBytes, String> {
    let source = program.data;
    let guest = emit_ops(program, ops, out, plan, bytes)?;
    check_definitions(&guest, source)?;
    let reference = direct(program);
    for code in [&reference.code, &guest.code] {
        use anka::anka64::{desc::Sem, isa::decode};
        if code
            .as_chunks::<4>()
            .0
            .iter()
            .any(|w| decode(u32::from_le_bytes(*w)).desc.semantics == Sem::Nop)
        {
            return Err("unexpected NOP in emitted guest".into());
        }
    }
    let direct = execute(&reference, frame, false)?;
    let edited = execute(&guest, frame, true)?;
    if direct
        != (ResultBytes {
            a: source[0][2].into(),
            c: source[2][2].into(),
        })
        || direct != edited
    {
        return Err(format!("direct {direct:?}, edited {edited:?}"));
    }
    Ok(edited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{allocate, encoding, plan, Inst, Operand, Pressure, VReg, HIGH, LOW, PTR};
    use anka::anka64::{
        desc::Sem,
        isa::{decode, R10},
    };

    fn fixture(input: Pressure) -> (Frame, Guest) {
        build(input, Frame::fixture())
    }

    fn build(input: Pressure, frame: Frame) -> (Frame, Guest) {
        let (f, out) = allocate(input).unwrap();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let guest = allocated(frame.layout, &out, &plan, &bytes).unwrap();
        (frame, guest)
    }

    #[test]
    fn nested_guest_stops_before_ret_with_caller_frame_intact() {
        let (frame, guest) = fixture(Pressure::new());
        let mut asm = Asm64::new();
        asm.pframe(0);
        asm.call(3);
        asm.punframe();
        asm.ret();
        let entry = asm.here() as u64 * 4;
        asm.pframe(1);
        let mut code = asm.to_bytes();
        code.extend_from_slice(&guest.code[4..]);
        let metadata = frame.frame_metadata(&[entry, code.len() as u64]).unwrap();
        let mut k = boot_image(&code, &metadata, frame.stack_top() + frame.size_bytes()).unwrap();
        let core = &mut k.processes[0].core;
        for pc in [4, entry] {
            assert!(matches!(core.step(&mut k.fabric), StepResult::Continue));
            assert_eq!(core.pc, pc);
        }
        let result = step_guest(&guest, frame.layout, true, core, &mut k.fabric).unwrap();
        assert_eq!(result, ResultBytes { a: 42, c: 73 });
        assert_eq!(core.pc, code.len() as u64 - 4);
        assert_eq!(core.frame_observation().unwrap().1, 1);
        for (pc, depth) in [(8, 1), (12, 0)] {
            assert!(matches!(core.step(&mut k.fabric), StepResult::Continue));
            assert_eq!(core.pc, pc);
            assert_eq!(core.frame_observation().unwrap().1, depth);
        }
    }

    #[test]
    fn wrong_local_can_preserve_handles_and_bytes_but_fails_source_check() {
        let frame = Frame::independent();
        let (f, out) = allocate(Pressure::new()).unwrap();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let source = defaults(frame.layout);
        let mut changed = source;
        changed[0][0] = 3;
        changed[2][0] = 0;
        let guest = emit(changed, &out, &plan, &bytes).unwrap();
        assert_eq!(
            execute(&guest, &frame, true).unwrap(),
            ResultBytes { a: 42, c: 73 }
        );
        assert!(check_definitions(&guest, source).is_err());
    }

    #[test]
    fn boundary_data_survives_swap_and_retirement() {
        let (f, out) = allocate(Pressure::swap()).unwrap();
        let frame = Frame::for_output(Layout::Independent, &out).unwrap();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let data = [[2, 15, 255], [3, 0, 128], [0, 9, 0]];
        assert_eq!(
            compare_ops(
                &frame,
                &out,
                &plan,
                &bytes,
                Program::baseline(data),
                &Program::baseline(data).operations()
            )
            .unwrap(),
            ResultBytes { a: 255, c: 0 }
        );
        retirement::check_data(&frame, &out, &plan, &bytes, data).unwrap();
        for field in [1, 2] {
            let mut bad = data;
            bad[1][field] += 1;
            assert!(compare_ops(
                &frame,
                &out,
                &plan,
                &bytes,
                Program::baseline(data),
                &Program::baseline(bad).operations()
            )
            .unwrap_err()
            .contains("differs from source"));
        }
    }

    #[test]
    fn rejects_missing_and_reordered_effects_before_encoding() {
        let (f, out) = allocate(Pressure::new().with_reads(&[Read::B])).unwrap();
        let frame = Frame::fixture();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let program = Program {
            data: defaults(frame.layout),
            reads: &[Read::B],
        };
        let mut ops = program.operations();
        let at = ops.iter().position(|op| *op == Operation::ReadB).unwrap();
        ops.remove(at);
        // Even with invalid bytes, stream admission must fail first.
        assert!(
            matches!(emit_ops(program,&ops,&out,&plan,&[]),Err(e) if e.contains("operation stream"))
        );
        ops.insert(at + 1, Operation::ReadB);
        assert!(
            matches!(emit_ops(program,&ops,&out,&plan,&[]),Err(e) if e.contains("operation stream"))
        );
    }

    #[test]
    fn repeated_reads_preserve_order_even_with_equal_bytes() {
        use Read::{A, B};
        let mut program = Program {
            data: defaults(Layout::Independent),
            reads: &[A, B, B, A],
        };
        program.data[1][2] = program.data[0][2];
        let (f, out) = allocate(Pressure::swap().with_reads(program.reads)).unwrap();
        let frame = Frame::for_output(Layout::Independent, &out).unwrap();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let mut ops = program.operations();
        compare_ops(&frame, &out, &plan, &bytes, program, &ops).unwrap();
        let mut guest = emit_ops(program, &ops, &out, &plan, &bytes).unwrap();
        ops.swap(3, 4);
        assert!(emit_ops(program, &ops, &out, &plan, &bytes).is_err());
        let at = guest.reads[2].0 * 4;
        let mut nop = Asm64::new();
        nop.nop();
        guest.code[at..at + 4].copy_from_slice(&nop.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "missing ordered read"
        );
    }

    #[test]
    fn skipped_early_read_of_zero_is_observable() {
        let (f, out) = allocate(Pressure::swap().with_reads(&[Read::B])).unwrap();
        let frame = Frame::for_output(Layout::Independent, &out).unwrap();
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let mut program = Program {
            data: defaults(frame.layout),
            reads: &[Read::B],
        };
        program.data[1][2] = 0;
        let ops = program.operations();
        compare_ops(&frame, &out, &plan, &bytes, program, &ops).unwrap();
        retirement::check_ops(&frame, &out, &plan, &bytes, program, &ops).unwrap();
        let mut guest = emit_ops(program, &ops, &out, &plan, &bytes).unwrap();
        let at = guest.reads[0].0 * 4;
        let mut nop = Asm64::new();
        nop.nop();
        guest.code[at..at + 4].copy_from_slice(&nop.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "missing ordered read"
        );
    }

    #[test]
    fn original_indices_detect_reordering_with_unchanged_edit_bytes() {
        let (f, out) = allocate(Pressure::new()).unwrap();
        let frame = Frame::fixture();
        let mut plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let indices = plan
            .iter()
            .enumerate()
            .filter_map(|(i, s)| matches!(s, Step::Original(_)).then_some(i))
            .collect::<Vec<_>>();
        plan.swap(indices[2], indices[3]);
        encoding::verify(&plan, &bytes).unwrap();
        assert!(
            matches!(allocated(frame.layout,&out,&plan,&bytes), Err(e) if e.contains("out-of-order"))
        );
    }

    #[test]
    fn swap_preserves_both_cells_and_retires_their_addresses() {
        let (f, out) = allocate(Pressure::swap()).unwrap();
        assert_eq!(out.edits.len(), 7);
        for (layout, temp) in [(Layout::Shared, 2), (Layout::Independent, 4)] {
            let frame = Frame::for_output(layout, &out).unwrap();
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let bytes = encoding::assemble(&plan).unwrap();
            assert_eq!(bytes.len(), 44);
            for (at, index) in [(4, 1), (12, temp), (24, temp), (36, 1)] {
                assert_eq!(&bytes[at..at + 4], &[index, 0, 0x80, 0xb6]);
            }
            compare(&frame, &out, &plan, &bytes).unwrap();
            retirement::check(&frame, &out, &plan, &bytes).unwrap();
        }
    }

    #[test]
    fn reloading_a_instead_of_b_breaks_the_swap() {
        let (f, out) = allocate(Pressure::swap()).unwrap();
        for layout in [Layout::Shared, Layout::Independent] {
            let frame = Frame::for_output(layout, &out).unwrap();
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let mut bytes = encoding::assemble(&plan).unwrap();
            bytes[24] = 1;
            assert!(encoding::verify(&plan, &bytes).is_err());
            let mut guest =
                allocated(layout, &out, &plan, &encoding::assemble(&plan).unwrap()).unwrap();
            // Redirect the first reload after verification to test guest observations too.
            let at = offset(&guest, Sem::PointerLoad) - 4;
            guest.code[at..at + 4].copy_from_slice(&bytes[24..28]);
            assert_eq!(
                execute(&guest, &frame, true).unwrap_err(),
                "B identity or tag changed before use"
            );
        }
    }

    #[test]
    fn moves_c_after_b_dies_in_both_layouts() {
        let (f, out) = allocate(Pressure::moving_c()).unwrap();
        assert_ne!(
            out.inst_allocs(Inst::new(4))[1],
            out.inst_allocs(Inst::new(5))[1]
        );
        for frame in [Frame::fixture(), Frame::independent()] {
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let bytes = encoding::assemble(&plan).unwrap();
            compare(&frame, &out, &plan, &bytes).unwrap();
            retirement::check(&frame, &out, &plan, &bytes).unwrap();
        }
    }

    #[test]
    fn moving_b_matches_reference_and_retires_in_both_layouts() {
        let (f, out) = allocate(Pressure::moving_b()).unwrap();
        for frame in [Frame::fixture(), Frame::independent()] {
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let bytes = encoding::assemble(&plan).unwrap();
            assert_eq!(bytes.len(), 24);
            assert_eq!(&bytes[12..16], &[0, 0, 0x18, 0x9a]);
            compare(&frame, &out, &plan, &bytes).unwrap();
            retirement::check(&frame, &out, &plan, &bytes).unwrap();
        }
    }

    #[test]
    fn missing_move_or_lost_tag_is_detected_before_b_read() {
        for clear_tag in [false, true] {
            for frame in [Frame::fixture(), Frame::independent()] {
                let (frame, mut guest) = build(Pressure::moving_b(), frame);
                let at = guest.defined_b.unwrap().0 * 4;
                let mut replacement = Asm64::new();
                if clear_tag {
                    replacement.mov(R8, R8);
                    let after = at + 4;
                    guest.code.splice(after..after, replacement.to_bytes());
                    guest.defined_c.0 += 1;
                    guest.use_bc.as_mut().unwrap().0 += 1;
                } else {
                    replacement.nop();
                    guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
                }
                assert_eq!(
                    execute(&guest, &frame, true).unwrap_err(),
                    "B identity or tag changed before use"
                );
            }
        }
    }

    #[test]
    fn default_guest_matches_direct_reads() {
        let (frame, guest) = fixture(Pressure::new());
        let direct = execute(&reference(frame.layout), &frame, false).unwrap();
        assert_eq!(direct, ResultBytes { a: 42, c: 73 });
        assert_eq!(execute(&guest, &frame, true).unwrap(), direct);
    }

    #[test]
    fn reloads_into_either_freed_pair_on_anka() {
        for pair in [LOW, HIGH] {
            let mut f = Pressure::new();
            let b = VReg::new(1, PTR);
            f.0[2].1[0] = Operand::reg_fixed_def(b, pair);
            f.0[4].1[0] = Operand::reg_fixed_use(b, pair);
            let (frame, guest) = fixture(f);
            assert_eq!(guest.a as usize, pair.hw_enc());
            assert_eq!(
                execute(&guest, &frame, true).unwrap(),
                ResultBytes { a: 42, c: 73 }
            );
        }
    }

    #[test]
    fn independent_handles_match_reference_for_both_pair_orders() {
        for pair in [LOW, HIGH] {
            let mut input = Pressure::new();
            let b = VReg::new(1, PTR);
            input.0[2].1[0] = Operand::reg_fixed_def(b, pair);
            input.0[4].1[0] = Operand::reg_fixed_use(b, pair);
            let (f, out) = allocate(input).unwrap();
            let shared = plan::lower(&f, &out, &Frame::fixture()).unwrap();
            let bytes = encoding::assemble(&shared).unwrap();
            let frame = Frame::independent();
            let plan = plan::lower(&f, &out, &frame).unwrap();
            assert_eq!(encoding::assemble(&plan).unwrap(), bytes);
            assert_eq!(
                compare(&frame, &out, &plan, &bytes).unwrap(),
                ResultBytes { a: 42, c: 73 }
            );
        }
    }

    #[test]
    fn swapped_tagged_handles_fail_even_after_correct_reads() {
        let (frame, mut guest) = build(Pressure::new(), Frame::independent());
        // The final bytes are already in R12 and R5. A cursor-only or
        // result-only comparison would miss this corruption.
        let at = offset(&guest, Sem::PointerUnframe);
        let mut swap = Asm64::new();
        swap.pmov(R10, guest.a);
        swap.pmov(guest.a, guest.c);
        swap.pmov(guest.c, R10);
        guest.code.splice(at..at, swap.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "live pointer identity mismatch after reads A=42, C=73"
        );
    }

    #[test]
    fn missing_reload_leaves_wrong_handle_with_same_cursor() {
        let (frame, mut guest) = build(Pressure::new(), Frame::independent());
        let at = offset(&guest, Sem::PointerLoad);
        let mut replacement = Asm64::new();
        replacement.nop();
        guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "live pointer identity mismatch after reads A=17, C=73"
        );
    }

    #[test]
    fn assigning_c_to_b_local_violates_independence() {
        let (frame, mut guest) = build(Pressure::new(), Frame::independent());
        let at = guest
            .code
            .as_chunks::<4>()
            .0
            .iter()
            .position(|w| {
                let insn = decode(u32::from_le_bytes(*w));
                insn.desc.semantics == Sem::PointerLocal && insn.imm == 3
            })
            .unwrap()
            * 4;
        let mut replacement = Asm64::new();
        replacement.plocal(guest.c, 2);
        guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "unexpected descriptor identities or cursors"
        );
    }

    fn offset(guest: &Guest, op: Sem) -> usize {
        guest
            .code
            .as_chunks::<4>()
            .0
            .iter()
            .position(|w| decode(u32::from_le_bytes(*w)).desc.semantics == op)
            .unwrap()
            * 4
    }

    // Mutate after round-trip verification to exercise the emulator itself.
    #[test]
    fn no_reload_leaves_b_instead_of_a() {
        let (frame, mut guest) = fixture(Pressure::new());
        let at = offset(&guest, Sem::PointerLoad);
        let mut replacement = Asm64::new();
        replacement.nop();
        guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "live pointer identity mismatch after reads A=17, C=73"
        );
    }

    #[test]
    fn identical_scalar_bits_cannot_authorize_the_store() {
        let (frame, mut guest) = fixture(Pressure::new());
        let at = offset(&guest, Sem::PointerRead);
        let store = offset(&guest, Sem::PointerStore);
        let mut replacement = Asm64::new();
        replacement.mov(R8, R8);
        guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
        let error = execute(&guest, &frame, true).unwrap_err();
        assert!(
            error.starts_with(&format!("guest at {store:#x}: Fault("))
                && error.contains("ControlFlowViolation"),
            "{error}"
        );
    }

    #[test]
    fn rejected_frame_never_executes() {
        let (frame, mut guest) = fixture(Pressure::new());
        let mut replacement = Asm64::new();
        replacement.plocal(R10, 2);
        let at = offset(&guest, Sem::PointerLocal);
        guest.code[at..at + 4].copy_from_slice(&replacement.to_bytes());
        assert_eq!(
            execute(&guest, &frame, true).unwrap_err(),
            "protected image admission failed"
        );
    }
}

#[cfg(test)]
#[path = "../protection/frame_loader.rs"]
mod frame_loader;
