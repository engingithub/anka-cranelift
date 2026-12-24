//! Interrupt an otherwise valid ordered read without changing the guest image.
use super::*;
use anka::anka64::state::FaultReason;

pub(super) struct Injection {
    pub(super) at: usize,
    stack: u64,
}

impl Injection {
    pub(super) fn check(
        &self,
        core: &mut Anka64Core,
        fabric: &mut Fabric,
        reg: u8,
    ) -> Result<(), String> {
        let pc = core.pc;
        let (tags, depth) = core.frame_observation().ok_or("missing live frame")?;
        let mask = 1 << (reg / 2);
        if depth != 1 || tags & mask == 0 {
            return Err("fault target was not live".into());
        }
        // An ordinary write of the same bits invalidates only this pair's tag.
        let before = core.r;
        core.write_register(reg as usize, before[reg as usize]);
        let state = Some((tags & !mask, depth));
        if core.r != before || core.frame_observation() != state {
            return Err("fault injection changed more than the source tag".into());
        }
        let stack = fabric.read_physical(self.stack, STACK_SIZE).to_vec();
        let result = core.step(fabric);
        if !matches!(&result, StepResult::Fault(f)
            if f.reason == FaultReason::ControlFlowViolation && f.pc == Some(pc))
            || core.pc != pc
            || core.r != before
            || core.frame_observation() != state
            || fabric.read_physical(self.stack, STACK_SIZE) != stack
        {
            return Err(format!("non-atomic read fault at {pc:#x}: {result:?}"));
        }
        Ok(())
    }
}

fn run(guest: &Guest, frame: &Frame, pressure: bool, index: usize) -> Result<(), String> {
    let mut k = boot(guest, frame)?;
    let core = &mut k.processes[0].core;
    let (obj, offset) = core
        .address_map
        .resolve(frame.stack_top() - STACK_SIZE)
        .ok_or("missing stack mapping")?;
    let stack = k.fabric.translate(obj, offset).ok_or("unplaced stack")?;
    let fault = Injection {
        at: guest.reads[index].0,
        stack,
    };
    if walk_guest(
        guest,
        frame.layout,
        pressure,
        core,
        &mut k.fabric,
        Some(&fault),
    )?
    .is_some()
    {
        return Err("guest completed past the selected read".into());
    }
    Ok(())
}

// The successful controls run in compare_ops. Boot fresh for each fault so
// the two consecutive B reads in ABBA are tested independently.
pub(crate) fn check_ops(
    frame: &Frame,
    out: &Output,
    plan: &[Step],
    bytes: &[u8],
    program: Program,
    ops: &[Operation],
) -> Result<usize, String> {
    if program.reads.len() < 3 {
        return Ok(0);
    }
    let reference = direct(program);
    let allocated = emit_ops(program, ops, out, plan, bytes)?;
    let mut checked = 0;
    for (guest, pressure) in [(&reference, false), (&allocated, true)] {
        if !guest
            .reads
            .iter()
            .map(|r| r.2)
            .eq(program.reads.iter().copied())
            || !guest.reads.windows(2).all(|w| w[0].0 < w[1].0)
            || guest.reads.last().unwrap().0 >= guest.defined_c.0 - 5
        {
            return Err("invalid pre-C read trace".into());
        }
        for index in 1..program.reads.len() - 1 {
            run(guest, frame, pressure, index)
                .map_err(|e| format!("allocated={pressure} read {}: {e}", index + 1))?;
            checked += 1;
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{allocate, encoding, plan, Pressure};
    use Read::{A, B};

    #[test]
    fn both_interior_reads_fault_on_both_paths() {
        for reads in [[B, A, B, A], [A, B, B, A]] {
            let (f, out) = allocate(Pressure::swap().with_reads(&reads)).unwrap();
            for layout in [Layout::Shared, Layout::Independent] {
                let frame = Frame::for_output(layout, &out).unwrap();
                let plan = plan::lower(&f, &out, &frame).unwrap();
                let bytes = encoding::assemble(&plan).unwrap();
                let mut data = defaults(layout);
                data[1][2] = data[0][2];
                let program = Program {
                    data,
                    reads: &reads,
                };
                let ops = program.operations();
                compare_ops(&frame, &out, &plan, &bytes, program, &ops).unwrap();
                assert_eq!(
                    check_ops(&frame, &out, &plan, &bytes, program, &ops).unwrap(),
                    4
                );
            }
        }
    }

    fn fixture() -> (Frame, Guest) {
        let frame = Frame::fixture();
        let guest = direct(Program {
            data: defaults(frame.layout),
            reads: &[A, B, B, A],
        });
        (frame, guest)
    }

    #[test]
    fn earlier_pointer_fault_does_not_satisfy_the_probe() {
        let (frame, mut guest) = fixture();
        // Replace B's initializing store with a read from an untagged pair.
        let pc = (guest.defined_b.unwrap().0 - 1) * 4;
        let mut asm = Asm64::new();
        asm.pread(R4, R2, 1);
        guest.code[pc..pc + 4].copy_from_slice(&asm.to_bytes());
        let error = run(&guest, &frame, false, 2).unwrap_err();
        assert!(
            error.starts_with(&format!("guest at {pc:#x}: Fault(")),
            "{error}"
        );
    }

    #[test]
    fn different_faulting_read_at_the_same_pc_is_rejected() {
        let (frame, mut guest) = fixture();
        let pc = guest.reads[2].0 * 4;
        let mut asm = Asm64::new();
        asm.pread(R4, R2, 1);
        guest.code[pc..pc + 4].copy_from_slice(&asm.to_bytes());
        assert_eq!(
            run(&guest, &frame, false, 2).unwrap_err(),
            "missing ordered read"
        );
    }
}
