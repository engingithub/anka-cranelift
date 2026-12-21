//! The allocated guest is a real callee. A second call can reuse its stack
//! range without changing the escaped registers or synthesizing pointer tags.
use super::*;
use anka::anka64::{
    isa::{R10, R4, SP},
    state::FaultReason,
};

#[derive(Clone, Copy, Debug)]
enum Access {
    Read,
    Reload(u32),
}

fn run(
    frame: &Frame,
    child: &Guest,
    last_local: u32,
    access: Access,
    reuse: bool,
    live: bool,
) -> Result<(), String> {
    // The parent calls the original guest, then optionally a sibling.
    // All functions have identical layouts. The parent sits above the
    // original fixture so that the child's data still begins at 0x8000.
    let mut probe = Asm64::new();
    if reuse {
        probe.pframe(2);
    }
    // Fresh data and spill at the same offsets in the current frame.
    // R4:R5 and R2:R3 are free after checking the child's output.
    probe.plocal(R4, child.data[0][0].into());
    probe.movi(R0, child.data[0][1].into());
    probe.padd(R4, R4, R0);
    probe.movi(R0, 91);
    probe.pwrite(R0, R4, 1);
    let slot = match access {
        Access::Read => crate::plan::SLOT,
        Access::Reload(index) => index,
    };
    probe.plocal(R2, slot);
    // R0 initially holds 91. A fresh cell must replace it with untagged null.
    probe.pload(R0, R2, 0);
    let cleared_index = probe.here() as u64;
    probe.pstore(R4, R2, 0);
    probe.movi(R0, 99); // nonzero destination sentinel for the reload probe
    let (target, source) = match access {
        Access::Read => (child.a, R4),
        Access::Reload(_) => (R10, R2),
    };
    // Keep the instruction under test and its PC identical in both runs.
    if live {
        probe.pmov(target, source);
    } else {
        probe.nop();
    }
    let probe_index = probe.here() as u64;
    match access {
        Access::Read => probe.pread(R12, target, 1),
        Access::Reload(_) => {
            probe.pload(R0, target, 0);
            probe.pread(R12, R0, 1);
        }
    }
    probe.punframe();
    probe.ret();

    let mut parent = Asm64::new();
    parent.pframe(0);
    let child_start = if reuse { 5 } else { 2 + probe.here() };
    parent.call(child_start - 1);
    // Keep the last allocator address intact. Materialize other cell
    // addresses after the reads and before PUNFRAME.
    let mut escape = Asm64::new();
    if matches!(access, Access::Reload(index) if index != last_local) {
        escape.plocal(R10, slot);
    }
    let child_end = child_start + child.code.len() as i32 / 4 + escape.here();
    if reuse {
        parent.call(child_end - 2);
        parent.punframe();
        parent.ret();
    } else {
        parent.words_mut().extend(probe.words_mut().iter().copied());
    }
    let mut code = parent.to_bytes();
    let mut entry = Asm64::new();
    entry.pframe(1);
    code.extend(entry.to_bytes());
    let exit = child.code.len() - 8;
    code.extend_from_slice(&child.code[4..exit]);
    code.extend(escape.to_bytes());
    code.extend_from_slice(&child.code[exit..]);
    let mut ends = vec![child_start as u64 * 4, child_end as u64 * 4];
    if reuse {
        code.extend(probe.to_bytes());
        ends.push(code.len() as u64);
    }
    let probe_start = if reuse { child_end as u64 } else { 2 };
    let cleared_pc = (probe_start + cleared_index) * 4;
    let probe_pc = (probe_start + probe_index) * 4;
    let retire_pc = (child_end as u64 - 2) * 4;
    let stop_pc = (child_start as u64 - 1) * 4; // parent RET has no caller
    let metadata = frame.frame_metadata(&ends)?;
    let top = frame
        .stack_top()
        .checked_add(frame.size_bytes())
        .ok_or("nested stack overflow")?;
    let execute = |core: &mut Anka64Core, fabric: &mut Fabric| -> Result<(), String> {
        let mut escaped = None;
        let mut returned = false;
        let mut passed = false;
        for _ in 0..code.len() / 4 {
            let pc = core.pc;
            let (tags, depth) = core.frame_observation().ok_or("missing frame state")?;
            let pair = |r: u8| [core.r[r as usize], core.r[r as usize + 1]];
            if pc == retire_pc {
                if child.reads.last().is_some_and(|&(_, _, r)| {
                    core.r[R4 as usize] != u64::from(child.data[r.slot()][2])
                }) {
                    return Err("child final ordered read mismatch".into());
                }
                if depth != 2
                    || core.r[R12 as usize] != u64::from(child.data[0][2])
                    || core.r[R5 as usize] != u64::from(child.data[2][2])
                    || tags & (1 << (target / 2)) == 0
                {
                    return Err("child did not reach a live tagged result".into());
                }
                escaped = Some((pair(target), core.r[SP as usize]));
            }
            if pc == 8 {
                if depth != 1
                    || core.r[SP as usize] != frame.stack_top()
                    || escaped.map(|p| p.0) != Some(pair(target))
                {
                    return Err("child did not retire and return intact".into());
                }
                returned = true;
            }
            if pc == cleared_pc && (pair(R0) != [0, 0] || tags & 1 != 0) {
                return Err("new spill slot did not yield untagged null".into());
            }
            if pc == probe_pc {
                let (old, sp) = escaped.ok_or("child never ran")?;
                let fresh = pair(source);
                if !returned
                    || depth != 1 + usize::from(reuse)
                    || (core.r[SP as usize] == sp) != reuse
                    || old[0] == fresh[0]
                    || old[1] != fresh[1]
                    || pair(target) != if live { fresh } else { old }
                    || tags & (1 << (target / 2)) == 0
                    || core.r[R12 as usize] != u64::from(child.data[0][2])
                    || core.r[0] != 99
                {
                    return Err("probe preconditions failed".into());
                }
                if !live {
                    let before = core.r;
                    let result = core.step(fabric);
                    let expected_fault = matches!(&result, StepResult::Fault(f)
                    if f.reason == FaultReason::ControlFlowViolation && f.pc == Some(pc));
                    if expected_fault
                        && core.pc == pc
                        && core.r == before
                        && core.frame_observation() == Some((tags, depth))
                    {
                        return Ok(());
                    }
                    return Err(format!(
                        "stale access at {pc:#x} did not fault atomically: {result:?}"
                    ));
                }
                passed = true;
            }
            if pc == stop_pc {
                if live
                    && passed
                    && depth == 0
                    && core.r[R12 as usize] == 91
                    && core.r[SP as usize] == top
                {
                    return Ok(());
                }
                return Err("control did not complete the fresh read and retire".into());
            }
            let step = core.step(fabric);
            if !matches!(step, StepResult::Continue) {
                return Err(format!("unexpected step at {pc:#x}: {step:?}"));
            }
        }
        Err("guest exceeded straight-line instruction budget".into())
    };
    let mut kernel = boot_image(&code, &metadata, top)?;
    execute(&mut kernel.processes[0].core, &mut kernel.fabric)
        .map_err(|e| format!("kernel: {e}"))?;
    #[cfg(test)]
    {
        let (mut core, mut fabric) = super::frame_loader::realm(&code, &metadata, top);
        core.admit_frame_image(&mut fabric, &code, &metadata, top - 0x1000, top)
            .map_err(|e| format!("VM admission: {e:?}"))?;
        execute(&mut core, &mut fabric).map_err(|e| format!("VM: {e}"))?;
    }
    Ok(())
}

pub(crate) fn check(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
) -> Result<(), String> {
    check_data(frame, out, plan, bytes, defaults(frame.layout))
}

pub(crate) fn check_data(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
    data: Data,
) -> Result<(), String> {
    let program = Program::baseline(data);
    check_ops(frame, out, plan, bytes, program, &program.operations())
}

pub(crate) fn check_ops(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
    program: Program,
    ops: &[Operation],
) -> Result<(), String> {
    let child = emit_ops(program, ops, out, plan, bytes)?;
    let last_local = plan
        .iter()
        .rev()
        .find_map(|step| match step {
            Step::Protected(crate::plan::Instruction::Plocal { index, .. }) => Some(*index),
            _ => None,
        })
        .ok_or("no spill address in plan")?;
    for access in std::iter::once(Access::Read).chain(frame.spill_indices().map(Access::Reload)) {
        for reuse in [false, true] {
            for live in [true, false] {
                run(frame, &child, last_local, access, reuse, live)
                    .map_err(|e| format!("{access:?} reuse={reuse} live={live}: {e}"))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{allocate, encoding, plan, Operand, Pressure, VReg, HIGH, LOW, PTR};

    fn exercise(frame: Frame) {
        for pair in [LOW, HIGH] {
            let mut input = Pressure::new();
            let b = VReg::new(1, PTR);
            input.0[2].1[0] = Operand::reg_fixed_def(b, pair);
            input.0[4].1[0] = Operand::reg_fixed_use(b, pair);
            let (f, out) = allocate(input).unwrap();
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let bytes = encoding::assemble(&plan).unwrap();
            check(&frame, &out, &plan, &bytes).unwrap();
        }
    }

    #[test]
    fn shared_local_expires_across_return_and_reuse() {
        exercise(Frame::fixture());
    }

    #[test]
    fn independent_locals_expire_across_return_and_reuse() {
        exercise(Frame::independent());
    }
}
