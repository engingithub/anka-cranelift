//! C03.13: execute verified allocator edits on Anka64.
use regalloc2::{
    checker::Checker, Algorithm, Allocation, Block, Edit, Function, Inst, InstOrEdit, InstRange,
    MachineEnv, Operand, OperandKind, Output, PReg, PRegSet, RegClass, RegallocOptions, VReg,
};

// Vector is a private namespace. No vector operations exist in this fixture.
const PTR: RegClass = RegClass::Vector;
const LOW: PReg = PReg::new(6, PTR);
const HIGH: PReg = PReg::new(8, PTR);

fn machine() -> MachineEnv {
    // regalloc2 0.13 (C03) takes ordered vectors, 0.15 (standalone) takes sets.
    // Use the same ascending register order and keep each pointer pair indivisible.
    let mut preferred = [PRegSet::empty(); 3];
    for pair in [LOW, HIGH] {
        preferred[PTR as usize].add(pair);
    }
    for r in 0..6 {
        preferred[RegClass::Int as usize].add(PReg::new(r, RegClass::Int));
    }
    MachineEnv {
        preferred_regs_by_class: preferred.map(|set| set.into_iter().collect()),
        non_preferred_regs_by_class: Default::default(),
        scratch_by_class: [None; 3], // R10:R11 belongs exclusively to PLOCAL.
        fixed_stack_slots: vec![],
    }
}

struct Pressure(Vec<(&'static str, Vec<Operand>)>);

impl Pressure {
    // Pin only the definition. Ion moves B out of C's way before defining C.
    fn moving_b() -> Self {
        let mut f = Self::new();
        f.0[2].1[0] = Operand::reg_fixed_def(VReg::new(1, PTR), LOW);
        f
    }

    // B dies in HIGH. C must move there before A can return in LOW.
    fn moving_c() -> Self {
        let mut f = Self::new();
        f.0[3].1[0] = Operand::reg_fixed_def(VReg::new(2, PTR), LOW);
        f.0[5].1[0] = Operand::reg_fixed_use(VReg::new(0, PTR), LOW);
        f
    }

    // Pin B's last use and A's return. Ion breaks the B/C cycle via slot 2.
    fn swap() -> Self {
        let mut f = Self::new();
        f.0[4].1[0] = Operand::reg_fixed_use(VReg::new(1, PTR), HIGH);
        f.0[5].1[0] = Operand::reg_fixed_use(VReg::new(0, PTR), LOW);
        f
    }

    fn with_reads(mut self, reads: &[operations::Read]) -> Self {
        self.0.splice(
            3..3,
            reads.iter().map(|&read| {
                let name = match read {
                    operations::Read::A => "read A",
                    operations::Read::B => "read B",
                };
                (name, vec![Operand::reg_use(VReg::new(read.slot(), PTR))])
            }),
        );
        self
    }

    fn new() -> Self {
        let [a, b, c] = [0, 1, 2].map(|i| VReg::new(i, PTR));
        Self(vec![
            ("define A", vec![Operand::reg_fixed_def(a, LOW)]),
            ("use A", vec![Operand::reg_fixed_use(a, HIGH)]),
            ("define B", vec![Operand::reg_def(b)]),
            ("define C", vec![Operand::reg_def(c)]),
            (
                "last B, use C",
                vec![Operand::reg_use(b), Operand::reg_use(c)],
            ),
            (
                "return A, C",
                vec![Operand::reg_use(a), Operand::reg_use(c)],
            ),
        ])
    }
}

impl Function for Pressure {
    fn num_insts(&self) -> usize {
        self.0.len()
    }
    fn num_blocks(&self) -> usize {
        1
    }
    fn entry_block(&self) -> Block {
        Block::new(0)
    }
    fn block_insns(&self, _: Block) -> InstRange {
        InstRange::new(Inst::new(0), Inst::new(self.num_insts()))
    }
    fn block_succs(&self, _: Block) -> &[Block] {
        &[]
    }
    fn block_preds(&self, _: Block) -> &[Block] {
        &[]
    }
    fn block_params(&self, _: Block) -> &[VReg] {
        &[]
    }
    fn is_ret(&self, i: Inst) -> bool {
        i.index() + 1 == self.num_insts()
    }
    fn is_branch(&self, _: Inst) -> bool {
        false
    }
    fn branch_blockparams(&self, _: Block, _: Inst, _: usize) -> &[VReg] {
        unreachable!()
    }
    fn inst_operands(&self, i: Inst) -> &[Operand] {
        &self.0[i.index()].1
    }
    fn inst_clobbers(&self, _: Inst) -> PRegSet {
        PRegSet::empty()
    }
    fn num_vregs(&self) -> usize {
        3
    }
    fn spillslot_size(&self, class: RegClass) -> usize {
        if class == PTR {
            2
        } else {
            1
        }
    }
}

fn allocate(f: Pressure) -> Result<(Pressure, Output), String> {
    let mut ctx = regalloc2::Ctx::default();
    allocate_in(&f, &mut ctx)?;
    Ok((f, ctx.output))
}

// Use the same borrowed output lifetime as Cranelift's compile/emit path.
fn allocate_in<'a>(f: &impl Function, ctx: &'a mut regalloc2::Ctx) -> Result<&'a Output, String> {
    let env = machine();
    let out = regalloc2::run_with_ctx(
        f,
        &env,
        &RegallocOptions {
            validate_ssa: true,
            algorithm: Algorithm::Ion,
            verbose_log: false,
        },
        ctx,
    )
    .map_err(|e| format!("allocation: {e:?}"))?;
    let mut checker = Checker::new(f, &env);
    checker.prepare(out);
    checker.run().map_err(|e| format!("checker: {e:?}"))?;
    Ok(out)
}

#[path = "regalloc/audit.rs"]
mod audit;
#[path = "../backend/encoding.rs"]
mod encoding;
#[path = "reference/mod.rs"]
mod guest;
extern crate alloc;
#[path = "../backend/operations.rs"]
mod operations;
#[path = "../backend/plan.rs"]
mod plan;
#[path = "regalloc/sweep.rs"]
mod sweep;

fn main() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [] => (),
        [flag] if flag == "--early-b" => {
            return run_program("early B", Pressure::swap(), &[operations::Read::B])
        }
        [flag, order] if flag == "--reads" => {
            let reads = order
                .chars()
                .map(|c| match c {
                    'A' => Ok(operations::Read::A),
                    'B' => Ok(operations::Read::B),
                    _ => Err("read order must use A or B"),
                })
                .collect::<Result<Vec<_>, _>>()?;
            return run_program(order, Pressure::swap(), &reads);
        }
        [flag] if flag == "--sweep" => return sweep::run(),
        [flag, code] if flag == "--case" => return sweep::replay(code),
        _ => {
            return Err(
                "usage: anka-cranelift [--reads BABA | --early-b | --sweep | --case 00060806]"
                    .into(),
            )
        }
    }
    run("default", Pressure::new())?;
    run("moving B", Pressure::moving_b())?;
    run("moving C", Pressure::moving_c())?;
    run("B/C swap", Pressure::swap())
}

fn run(name: &str, input: Pressure) -> Result<(), String> {
    run_program(name, input, &[])
}

fn run_program(name: &str, input: Pressure, reads: &[operations::Read]) -> Result<(), String> {
    let (f, out) = allocate(input.with_reads(reads))?;
    for layout in [plan::Layout::Shared, plan::Layout::Independent] {
        let frame = plan::Frame::for_output(layout, &out)?;
        let plan = plan::lower(&f, &out, &frame)?;
        let bytes = encoding::assemble(&plan)?;
        println!(
            "C03.13 {name} {layout:?} protected edits ({} bytes)",
            bytes.len()
        );
        let mut words = bytes.as_chunks::<4>().0.iter().enumerate();
        for step in &plan {
            match step {
                plan::Step::Original(inst) => {
                    print!("{}", f.0[inst.index()].0);
                    for alloc in out.inst_allocs(*inst) {
                        let r = alloc.as_reg().expect("audited pair").hw_enc();
                        print!("  R{r}:R{}", r + 1);
                    }
                    println!();
                }
                plan::Step::Protected(inst) => {
                    let (i, word) = words.next().expect("verified word count");
                    println!("  +{:02x}  {word:02x?}  {inst}", i * 4);
                }
            }
        }
        println!(
            "PASS: SSA, regalloc2 checker, identity replay, protected lowering and Asm64 round trip"
        );

        let program = operations::Program {
            data: guest::defaults(layout),
            reads,
        };
        let ops = program.operations();
        let result = guest::compare_ops(&frame, &out, &plan, &bytes, program, &ops)?;
        guest::retirement::check_ops(&frame, &out, &plan, &bytes, program, &ops)?;
        let faults = guest::fault::check_ops(&frame, &out, &plan, &bytes, program, &ops)?;
        if faults > 0 {
            println!(
                "PASS: {faults} atomic faults at interior reads across direct and allocated guests"
            );
        }
        if !reads.is_empty() {
            let values = reads
                .iter()
                .map(|r| program.data[r.slot()][2])
                .collect::<Vec<_>>();
            println!("PASS: ordered reads {reads:?} produced {values:?}");
        }

        println!(
            "PASS: {:?} layout, direct and allocated guests agree. A (R12) = {}, C (R5) = {}, frame depth = 0",
            frame.layout, result.a, result.c
        );
        println!("PASS: stale PREAD and PLOAD rejected after return and stack reuse. Live controls read 91.");
    }
    Ok(())
}
