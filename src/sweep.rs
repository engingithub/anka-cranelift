//! Exhaust the register constraints of the six-instruction pressure fixture.
use super::*;
use plan::{Frame, Layout};
use std::collections::HashSet;

// Digits are in operand order. 0 leaves the pair free, 6 and 8 pin it.
fn input(code: &str) -> Result<Pressure, String> {
    if code.len() != 8 {
        return Err("expected eight pair constraints".into());
    }
    let mut f = Pressure::new();
    for (op, digit) in f.0.iter_mut().flat_map(|(_, ops)| ops).zip(code.bytes()) {
        let v = op.vreg();
        let pair = match digit {
            b'0' => None,
            b'6' => Some(LOW),
            b'8' => Some(HIGH),
            _ => return Err("pair constraints must use 0, 6 or 8".into()),
        };
        *op = match (op.kind(), pair) {
            (OperandKind::Def, None) => Operand::reg_def(v),
            (OperandKind::Use, None) => Operand::reg_use(v),
            (OperandKind::Def, Some(r)) => Operand::reg_fixed_def(v, r),
            (OperandKind::Use, Some(r)) => Operand::reg_fixed_use(v, r),
        };
    }
    if conflict(code.as_bytes()) {
        return Err("simultaneous operands require distinct pairs".into());
    }
    Ok(f)
}

fn conflict(d: &[u8]) -> bool {
    [4, 6].into_iter().any(|i| d[i] != b'0' && d[i] == d[i + 1])
}

fn cases() -> impl Iterator<Item = String> {
    (0..3usize.pow(8)).map(|mut n| {
        let mut digits = [0; 8];
        for d in digits.iter_mut().rev() {
            *d = b"068"[n % 3];
            n /= 3;
        }
        String::from_utf8(digits.to_vec()).unwrap()
    })
}

#[derive(Default, Debug)]
struct Coverage {
    conflicts: usize,
    by_cells: [usize; 3],
    unique: usize,
}

fn sweep() -> Result<Coverage, String> {
    let mut coverage = Coverage::default();
    let mut seen = HashSet::new();
    let mut ctx = regalloc2::Ctx::default();
    for code in cases() {
        if conflict(code.as_bytes()) {
            coverage.conflicts += 1;
            continue;
        }
        let f = input(&code)?;
        let out = allocate_in(&f, &mut ctx).map_err(|e| format!("case {code}: {e}"))?;
        // Different input constraints may yield identical allocations. Include
        // the insertion points because edit bytes alone omit their timing.
        let edits = out
            .edits
            .iter()
            .map(|(at, Edit::Move { from, to })| (*at, *from, *to))
            .collect::<Vec<_>>();
        let first = seen.insert((out.allocs.clone(), edits));
        for layout in [Layout::Shared, Layout::Independent] {
            let check = || -> Result<(), String> {
                let frame = Frame::for_output(layout, out)?;
                let plan = plan::lower(&f, out, &frame)?;
                let bytes = encoding::assemble(&plan)?;
                guest::compare(&frame, out, &plan, &bytes)?;
                if first {
                    guest::retirement::check(&frame, out, &plan, &bytes)?;
                }
                Ok(())
            };
            check().map_err(|e| format!("case {code} {layout:?}: {e}; edits {:?}", out.edits))?;
        }
        coverage.by_cells[out.num_spillslots / 2 - 1] += 1;
    }
    coverage.unique = seen.len();
    Ok(coverage)
}

pub(super) fn run() -> Result<(), String> {
    let c = sweep()?;
    let count: usize = c.by_cells.iter().sum();
    println!("C02.10: {count} feasible inputs, {} conflicting constraints excluded, {} distinct schedules",c.conflicts,c.unique);
    println!(
        "Inputs by spill cells: 1 = {}, 2 = {}, 3 = {}",
        c.by_cells[0], c.by_cells[1], c.by_cells[2]
    );
    println!("PASS: {} direct/allocated comparisons, both layouts and retirement checks for every distinct schedule",2*count);
    Ok(())
}

pub(super) fn replay(code: &str) -> Result<(), String> {
    super::run(code, input(code)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_reads_keep_both_copies_live_without_an_extra_pmov() {
        use operations::Read::{A, B};
        for reads in [&[A, A, B][..], &[A, A, B, B], &[B, A, A, B], &[B, B, A, A]] {
            for code in ["00060806", "00060800", "00080600"] {
                let (f, out) = allocate(input(code).unwrap().with_reads(reads)).unwrap();
                let frame = Frame::for_output(Layout::Independent, &out).unwrap();
                let steps = plan::lower(&f, &out, &frame).unwrap();
                let raw = out
                    .edits
                    .iter()
                    .filter(|(_, Edit::Move { from, to })| from.is_reg() && to.is_reg())
                    .count();
                let emitted = steps
                    .iter()
                    .filter(|step| {
                        matches!(step, plan::Step::Protected(plan::Instruction::Pmov { .. }))
                    })
                    .count();
                assert_eq!(emitted + 1, raw, "{code} {reads:?}");
                let bytes = encoding::assemble(&steps).unwrap();
                let program = operations::Program {
                    data: guest::defaults(frame.layout),
                    reads,
                };
                guest::compare_ops(&frame, &out, &steps, &bytes, program, &program.operations())
                    .unwrap();
            }
        }
    }

    #[test]
    fn redundant_pair_move_cannot_be_duplicated_or_be_a_self_copy() {
        use operations::Read::{A, B};
        let (f, mut out) = allocate(input("00060800").unwrap().with_reads(&[A, A, B])).unwrap();
        let index = out
            .edits
            .iter()
            .position(|(_, Edit::Move { from, to })| from.is_reg() && to.is_reg())
            .unwrap();
        out.edits.insert(index, out.edits[index].clone());
        assert!(audit::replay(&f, &out)
            .unwrap_err()
            .contains("duplicate pair move"));
        out.edits.remove(index);
        let Edit::Move { from, to } = &mut out.edits[index].1;
        *to = *from;
        assert!(audit::replay(&f, &out).is_err());
    }

    #[test]
    fn surviving_register_copy_saves_one_reload() {
        use operations::Read::{A, B};
        let (f, out) = allocate(input("00060800").unwrap().with_reads(&[B, A, B, A])).unwrap();
        let frame = Frame::for_output(Layout::Independent, &out).unwrap();
        let steps = plan::lower(&f, &out, &frame).unwrap();
        let reloads = out
            .edits
            .iter()
            .filter(|(_, Edit::Move { from, .. })| from.is_stack())
            .count();
        let loads = steps
            .iter()
            .filter(|step| matches!(step, plan::Step::Protected(plan::Instruction::Pload { .. })))
            .count();
        assert_eq!(loads + 1, reloads);
    }

    #[test]
    fn exhaustive_differential_coverage() {
        let coverage = sweep().unwrap();
        assert_eq!(coverage.conflicts, 2592);
        assert_eq!(coverage.by_cells, [2665, 1196, 108]);
        assert_eq!(coverage.unique, 120);
    }

    #[test]
    fn case_codes_are_unique_and_conflicts_are_explicit() {
        assert_eq!(cases().collect::<HashSet<_>>().len(), 6561);
        for invalid in ["", "0000000", "00000009", "00006600", "00000088"] {
            assert!(input(invalid).is_err());
        }
        for code in ["00000000", "68006886", "00060806"] {
            input(code).unwrap();
        }
    }

    #[test]
    fn third_cell_keeps_the_cycle_copy_separate() {
        let (f, mut out) = allocate(input("00060806").unwrap()).unwrap();
        assert_eq!(out.num_spillslots, 6);
        for (layout, indices) in [
            (Layout::Shared, [1, 2, 3]),
            (Layout::Independent, [1, 4, 5]),
        ] {
            let frame = Frame::for_output(layout, &out).unwrap();
            assert_eq!(frame.spill_indices().collect::<Vec<_>>(), indices);
            let plan = plan::lower(&f, &out, &frame).unwrap();
            let mut bytes = encoding::assemble(&plan).unwrap();
            assert_eq!(bytes.len(), 52);
            bytes[16] = indices[1] as u8;
            assert!(encoding::verify(&plan, &bytes).is_err());
        }
        out.num_spillslots = 4;
        assert!(audit::replay(&f, &out).unwrap_err().contains("slot count"));
        out.num_spillslots = 8;
        assert!(Frame::for_output(Layout::Shared, &out).is_err());
    }
}
