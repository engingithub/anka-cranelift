//! Isolated VCode probe. No Anka pseudo goes through the RISC-V emitter.
use super::*;
use crate::cursor::{Cursor, FuncCursor};
use crate::flowgraph::ControlFlowGraph;
use crate::ir::{AbiParam, InstBuilder, RelSourceLoc, types};
use crate::machinst::{
    BlockLoweringOrder, VCodeBuildDirection, VCodeBuilder, VCodeConstants, VRegAllocator, Writable,
};
use inst::Inst;
use regalloc2::{MachineEnv, PReg, RegClass};

pub(super) fn pair(n: u8) -> Reg {
    assert!(matches!(n, 6 | 8));
    Reg::from(PReg::new(n as usize, RegClass::Vector))
}

fn setup() -> (Riscv64Backend, Function, DominatorTree, LoopAnalysis) {
    let flags = Flags::new(shared_settings::builder());
    let isa_flags = riscv_settings::Flags::new(&flags, &riscv_settings::builder());
    let backend = Riscv64Backend::new_with_flags(
        "riscv64-unknown-linux-gnu".parse().unwrap(),
        flags,
        isa_flags,
    );
    let mut f = Function::new();
    f.signature.params.push(AbiParam::new(types::I64));
    f.signature.returns.push(AbiParam::new(types::I64));
    let block = f.dfg.make_block();
    let arg = f.dfg.append_block_param(block, types::I64);
    let mut pos = FuncCursor::new(&mut f);
    pos.insert_block(block);
    let result = pos.ins().iadd_imm_s(arg, 7);
    pos.ins().return_(&[result]);
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&f);
    let mut dom = DominatorTree::new();
    dom.compute(&f, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(&f, &cfg, &dom);
    (backend, f, dom, loops)
}

#[path = "operations.rs"]
pub mod operations;
use operations::{Operation, Program, Read};

/// Private construction keeps the pseudo opcodes and their operands together.
pub struct Capture(VCode<Inst>, Option<Vec<Operation>>);
impl Capture {
    /// Inspect the actual backend stream, including negative controls.
    pub fn function(&self) -> &impl regalloc2::Function {
        &self.0
    }
    /// Decode finalized instructions and check register identity and source order.
    pub fn operations(&self) -> Option<Vec<Operation>> {
        use Operation::*;
        let source = self.1.as_ref()?;
        self.0.anka_env.as_ref()?;
        let mut regs = Vec::new();
        let mut ops = Vec::new();
        for inst in &self.0.insts {
            let op = match *inst {
                Inst::AnkaDef {
                    rd,
                    local,
                    cursor,
                    byte,
                    ..
                } => {
                    let reg = rd.to_reg();
                    if regs.contains(&reg) {
                        return None;
                    }
                    regs.push(reg);
                    let data = [local, cursor, byte];
                    match regs.len() {
                        1 => DefineA(data),
                        2 => DefineB(data),
                        3 => DefineC(data),
                        _ => return None,
                    }
                }
                Inst::AnkaRead { src, .. } if regs.first() == Some(&src) => ReadA,
                Inst::AnkaRead { src, .. } if regs.get(1) == Some(&src) => ReadB,
                Inst::AnkaPair {
                    a, b, exit: false, ..
                } if regs.get(1) == Some(&a) && regs.get(2) == Some(&b) => ObserveBC,
                Inst::AnkaPair {
                    a, b, exit: true, ..
                } if regs.first() == Some(&a) && regs.get(2) == Some(&b) => ReturnAC,
                _ => return None,
            };
            ops.push(op);
        }
        (&ops == source).then_some(ops)
    }

    /// Require opcode and effect admission before allocator access.
    pub fn protected(&self) -> Option<&impl regalloc2::Function> {
        self.operations()?;
        Some(&self.0)
    }
}

/// Corrupt the finalized stream without changing the source contract.
pub fn check_mutations(env: MachineEnv) -> Result<(), String> {
    let source = Program {
        data: protected::DEFAULT.map(|row| row.map(|x| x as u8)),
        reads: &[Read::B, Read::A, Read::B, Read::A],
    };
    let mut capture = fixture([0; 8], env, false, source)?;
    let at = capture
        .operations()
        .ok_or("positive stream rejected")?
        .iter()
        .position(|op| *op == Operation::ReadB)
        .ok_or("no B read")?;
    // A different read order would itself be legal in a different source.
    // It must still fail against this source, including when the last read agrees.
    capture.0.insts.swap(at, at + 1);
    if capture.protected().is_some() {
        return Err("legal but different read order admitted".into());
    }
    capture.0.insts.swap(at, at + 1);
    capture.0.insts.insert(at, capture.0.insts[at].clone());
    if capture.protected().is_some() {
        return Err("duplicate read admitted".into());
    }
    capture.0.insts.remove(at);
    let read = capture.0.insts.remove(at);
    if capture.protected().is_some() {
        return Err("missing B read accepted".into());
    }
    capture.0.insts.insert(at + 4, read);
    if capture.protected().is_some() {
        return Err("reordered B read accepted".into());
    }
    Ok(())
}

/// Lower real integer CLIF through the stock RISC-V backend and stop before emit.
pub fn control(ctx: &mut regalloc2::Ctx) -> Capture {
    let (backend, f, dom, loops) = setup();
    Capture(
        backend
            .compile_vcode(&f, &dom, &loops, ctx, &mut ControlPlane::default())
            .unwrap(),
        None,
    )
}

#[path = "protected.rs"]
mod protected;

/// Lower the verified protected CLIF fixture before allocating registers.
pub fn fixture(
    pins: [u8; 8],
    env: MachineEnv,
    independent: bool,
    program: Program,
) -> Result<Capture, String> {
    protected::build(pins, env, false, independent, program)
}

/// Substitute an ordinary vector use after successful CLIF admission.
pub fn negative(env: MachineEnv) -> Result<Capture, String> {
    protected::build(
        [0; 8],
        env,
        true,
        false,
        Program::baseline(protected::DEFAULT.map(|row| row.map(|x| x as u8))),
    )
}

/// All malformed protected inputs must pass CLIF verification and fail admission.
pub fn controls() -> Result<String, String> {
    protected::controls()
}

/// Scalar caller probe, separate from the protected marker dialect.
#[path = "caller.rs"]
pub mod caller;
