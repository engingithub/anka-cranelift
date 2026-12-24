//! Compare the isolated Cranelift machine stream with standalone allocation.
use super::*;
use cranelift_codegen::isa::riscv64::anka as bridge;
use regalloc2::ProgPoint;

fn edits(out: &Output) -> Vec<(ProgPoint, Allocation, Allocation)> {
    out.edits
        .iter()
        .map(|(at, Edit::Move { from, to })| (*at, *from, *to))
        .collect()
}

fn check_operands(f: &impl Function, expected: &Pressure) -> Result<(), String> {
    if f.num_insts() != expected.num_insts() || f.num_blocks() != 1 {
        return Err("wrong VCode shape".into());
    }
    let mut ids = [None; 3];
    for i in 0..f.num_insts() {
        let at = Inst::new(i);
        let got = f.inst_operands(at);
        let want = expected.inst_operands(at);
        if got.len() != want.len() {
            return Err(format!("operand count at {i}"));
        }
        for (a, b) in got.iter().zip(want) {
            let id = ids[b.vreg().vreg()].get_or_insert(a.vreg());
            if *id != a.vreg()
                || a.vreg().class() != PTR
                || a.kind() != b.kind()
                || a.pos() != b.pos()
                || a.constraint() != b.constraint()
            {
                return Err(format!("operand mismatch at {i}: {a:?} vs {b:?}"));
            }
        }
    }
    Ok(())
}

// Hold registers fixed while varying source data independently.
fn profiles(layout: plan::Layout) -> [guest::Data; 4] {
    let base = guest::defaults(layout);
    let mut bytes = base;
    for (row, byte) in bytes.iter_mut().zip([255, 0, 128]) {
        row[2] = byte;
    }
    let mut cursors = base;
    for (row, cursor) in cursors.iter_mut().zip([15, 0, 9]) {
        row[1] = cursor;
    }
    let extra = match layout {
        plan::Layout::Shared => [[0, 0, 0], [0, 15, 255], [0, 1, 1]],
        plan::Layout::Independent => [[3, 3, 42], [0, 3, 17], [2, 3, 73]],
    };
    [base, bytes, cursors, extra]
}

pub(crate) struct Leaf {
    pub frame: plan::Frame,
    pub out: Output,
    pub steps: Vec<plan::Step>,
    pub bytes: Vec<u8>,
    pub program: operations::Program<'static>,
    pub ops: Vec<operations::Operation>,
}

fn leaf(byte: u8) -> Result<Leaf, String> {
    use operations::Read::{A, B};
    let reads = &[A, B, B, A];
    let layout = plan::Layout::Independent;
    let mut data = guest::defaults(layout);
    data[2][2] = byte;
    let program = operations::Program { data, reads };
    let code = "68008060";
    let pins = code
        .as_bytes()
        .first_chunk::<8>()
        .unwrap()
        .map(|x| x - b'0');
    let capture = bridge::fixture(pins, machine(), true, program)?;
    let ops = capture.operations().ok_or("invalid main VCode")?;
    let f = capture.protected().ok_or("unprotected main")?;
    check_operands(f, &sweep::input(code)?.with_reads(reads))?;
    let mut ctx = regalloc2::Ctx::default();
    let out = allocate_in(f, &mut ctx)?;
    let frame = plan::Frame::for_output(layout, out)?;
    let p = plan::lower(f, out, &frame)?;
    let bytes = encoding::assemble(&p)?;
    Ok(Leaf {
        frame,
        out: ctx.output,
        steps: p,
        bytes,
        program,
        ops,
    })
}

pub(super) fn run(aom_only: bool) -> Result<(), String> {
    guest::aom::check(&leaf(73)?, &leaf(91)?)?;
    if aom_only {
        return Ok(());
    }
    let mut ctx = regalloc2::Ctx::default();
    let control = bridge::control(&mut ctx);
    let f = control.function();
    if control.protected().is_some()
        || audit::replay(f, &ctx.output).is_ok()
        || ctx.output.allocs.is_empty()
    {
        return Err("integer control was empty or admitted".into());
    }
    println!(
        "RISC-V control: {} instructions, {:?}, edits {:?}; protected path rejected",
        f.num_insts(),
        ctx.output.allocs,
        ctx.output.edits
    );
    for i in 0..f.num_insts() {
        println!("  {i}: {:?}", f.inst_operands(Inst::new(i)));
    }
    println!("Admitted protected CLIF\n{}", bridge::controls()?);
    println!("PASS: 15 verifier-valid CLIF negative controls rejected before allocation");
    let negative = bridge::negative(machine())?;
    let untrusted = negative.function();
    check_operands(untrusted, &sweep::input("00000000")?)?;
    let out = allocate_in(untrusted, &mut ctx)?;
    audit::replay(untrusted, out)?;
    if negative.protected().is_some() {
        return Err("ordinary vector use admitted".into());
    }
    println!("PASS: ordinary vector use passed operand replay but failed opcode admission");
    bridge::check_mutations(machine())?;
    println!("PASS: missing, duplicated and reordered finalized reads rejected before allocation");
    read_matrix()
}

// Independent standalone Ion baselines per order, before the layout/profile
// expansion: counts by spill cells and distinct timed allocation schedules.
const BASELINES: [(&str, [usize; 3], usize); 31] = [
    ("", [2665, 1196, 108], 120),
    ("A", [2255, 1714, 0], 151),
    ("B", [2771, 1126, 72], 108),
    ("AA", [1895, 2074, 0], 130),
    ("AB", [2736, 1233, 0], 173),
    ("BA", [2308, 1661, 0], 181),
    ("BB", [2771, 1126, 72], 108),
    ("AAA", [1739, 2230, 0], 120),
    ("AAB", [2718, 1227, 24], 217),
    ("ABA", [2272, 1697, 0], 222),
    ("ABB", [2771, 1198, 0], 134),
    ("BAA", [2308, 1661, 0], 207),
    ("BAB", [2771, 1198, 0], 134),
    ("BBA", [2283, 1686, 0], 164),
    ("BBB", [2771, 1126, 72], 108),
    ("AAAA", [1739, 2230, 0], 120),
    ("AAAB", [2467, 1487, 15], 230),
    ("AABA", [1842, 2127, 0], 244),
    ("AABB", [2785, 1160, 24], 148),
    ("ABAA", [1724, 2245, 0], 225),
    ("ABAB", [2736, 1233, 0], 166),
    ("ABBA", [2282, 1687, 0], 195),
    ("ABBB", [2771, 1198, 0], 134),
    ("BAAA", [1574, 2395, 0], 224),
    ("BAAB", [2736, 1209, 24], 167),
    ("BABA", [2282, 1687, 0], 197),
    ("BABB", [2771, 1198, 0], 134),
    ("BBAA", [2308, 1661, 0], 197),
    ("BBAB", [2771, 1198, 0], 134),
    ("BBBA", [2283, 1686, 0], 164),
    ("BBBB", [2771, 1126, 72], 108),
];

#[derive(Default, Debug)]
struct Coverage {
    cells: [usize; 3],
    schedules: usize,
    faults: usize,
}

fn read_matrix() -> Result<(), String> {
    use std::collections::HashSet;
    let cases: Vec<_> = sweep::cases()
        .filter(|c| !sweep::conflict(c.as_bytes()))
        .collect();
    if cases.len() != 3969 || cases.iter().collect::<HashSet<_>>().len() != 3969 {
        return Err("constraint coverage changed".into());
    }
    // There are exactly 31 different binary strings of length zero through four.
    let mut orders = HashSet::new();
    for (name, _, _) in BASELINES {
        if name.len() > 4 || !name.bytes().all(|b| matches!(b, b'A' | b'B')) || !orders.insert(name)
        {
            return Err(format!("invalid or repeated read order {name:?}"));
        }
    }
    let mut total = Coverage::default();
    // Bound concurrent codegen contexts. Each order has its own schedule map.
    for batch in BASELINES.chunks(4) {
        let results = std::thread::scope(|scope| {
            let jobs: Vec<_> = batch
                .iter()
                .map(|&(name, _, _)| {
                    let cases = &cases;
                    scope.spawn(move || run_order(name, cases))
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().expect("read sweep panicked"))
                .collect::<Result<Vec<_>, String>>()
        })?;
        for (&(name, cells, schedules), result) in batch.iter().zip(results) {
            if result.cells != cells.map(|n| n * 8) || result.schedules != schedules * 8 {
                return Err(format!("coverage changed for reads={name:?}: {result:?}"));
            }
            println!(
                "PASS reads={name:?}: {:?} inputs by cell count, {} guest comparisons, {} faults",
                result.cells, result.schedules, result.faults
            );
            for (sum, n) in total.cells.iter_mut().zip(result.cells) {
                *sum += n;
            }
            total.schedules += result.schedules;
            total.faults += result.faults;
        }
    }
    println!("PASS: {} orders x {} constraints, {} CLIF/VCode checks, 0 allocation differences, {} guest and retirement comparisons, {} atomic faults",orders.len(),cases.len(),total.cells.iter().sum::<usize>(),total.schedules,total.faults);
    Ok(())
}

fn run_order(name: &str, cases: &[String]) -> Result<Coverage, String> {
    use operations::Read::{A, B};
    let reads: Vec<_> = name
        .bytes()
        .map(|b| if b == b'A' { A } else { B })
        .collect();
    measure(&reads, cases).map_err(|e| format!("reads={name:?}: {e}"))
}

fn measure(reads: &[operations::Read], cases: &[String]) -> Result<Coverage, String> {
    let mut ctx = regalloc2::Ctx::default();
    let mut counts = [0; 3];
    let mut faults = 0;
    use std::collections::hash_map::{Entry, HashMap};
    let mut seen = HashMap::new();
    for code in cases {
        let mut check = || -> Result<(), String> {
            let input = sweep::input(code)?;
            let (expected, reference) = allocate(input.with_reads(reads))?;
            let reference_edits = edits(&reference);
            let pins = code
                .as_bytes()
                .first_chunk::<8>()
                .unwrap()
                .map(|x| x - b'0');
            for layout in [plan::Layout::Shared, plan::Layout::Independent] {
                for (profile, source) in profiles(layout).into_iter().enumerate() {
                    let independent = layout == plan::Layout::Independent;
                    let program = operations::Program {
                        data: source,
                        reads,
                    };
                    let capture = bridge::fixture(pins, machine(), independent, program)?;
                    let ops = capture.operations().ok_or("invalid VCode stream")?;
                    if ops != program.operations() {
                        return Err("decoded operations differ from source".into());
                    }
                    let f = capture.protected().ok_or("unrecognized opcodes")?;
                    check_operands(f, &expected)?;
                    let out = allocate_in(f, &mut ctx)?;
                    let stream = edits(out);
                    let same = out.inst_alloc_offsets == reference.inst_alloc_offsets
                        && out.allocs == reference.allocs
                        && out.num_spillslots == reference.num_spillslots
                        && stream == reference_edits;
                    if !same {
                        return Err("allocation differs from standalone".into());
                    }
                    let frame = plan::Frame::for_output(layout, out)?;
                    let p = plan::lower(f, out, &frame)?;
                    let bytes = encoding::assemble(&p)?;
                    counts[out.num_spillslots / 2 - 1] += 1;
                    // Only execution is shared. Preserve edit timing, including
                    // allocator moves that lowering proved redundant.
                    let key = (
                        independent,
                        profile,
                        out.inst_alloc_offsets.clone(),
                        out.allocs.clone(),
                        out.num_spillslots,
                        stream,
                    );
                    let entry = match seen.entry(key) {
                        Entry::Occupied(previous) => {
                            if previous.get() != &bytes {
                                return Err("same allocation produced different edit bytes".into());
                            }
                            continue;
                        }
                        Entry::Vacant(entry) => entry,
                    };
                    guest::compare_ops(&frame, out, &p, &bytes, program, &ops)
                        .map_err(|e| format!("{layout:?} profile {profile}: {e}"))?;
                    faults += guest::fault::check_ops(&frame, out, &p, &bytes, program, &ops)?;
                    guest::retirement::check_ops(&frame, out, &p, &bytes, program, &ops)?;
                    entry.insert(bytes);
                }
            }
            Ok(())
        };
        check().map_err(|e| format!("{code}: {e}"))?;
    }
    if faults != 2 * reads.len().saturating_sub(2) * seen.len() {
        return Err("missing interior read fault checks".into());
    }
    Ok(Coverage {
        cells: counts,
        schedules: seen.len(),
        faults,
    })
}
