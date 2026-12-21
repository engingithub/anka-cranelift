//! Minimal, verified CLIF dialect for the protected fixture programs.
//! Calls are private markers consumed here. None becomes a guest call.
use super::*;
use crate::ir::{ExtFuncData, ExternalName, FuncRef, InstructionData, Opcode, Signature, Value};
use crate::settings::Configurable;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Good,
    WrongOrigin,
    Integer,
    Vector,
    Impostor,
    EarlyB,
    WrongRead,
    WrongReturn,
    SwapDefs,
}

struct Input {
    f: Function,
    issue: [FuncRef; 3],
    read: FuncRef,
    read_b: FuncRef,
    observe: FuncRef,
}

fn marker(f: &mut Function, name: &str, args: &[Type], result: Option<Type>) -> FuncRef {
    let mut sig = Signature::new(f.signature.call_conv);
    sig.params.extend(args.iter().copied().map(AbiParam::new));
    sig.returns.extend(result.map(AbiParam::new));
    let signature = f.import_signature(sig);
    f.import_function(ExtFuncData {
        name: ExternalName::testcase(name),
        signature,
        colocated: false,
        patchable: false,
    })
}

pub(super) const DEFAULT: [[i64; 3]; 3] = [[0, 3, 42], [0, 4, 17], [0, 5, 73]];

fn issue(pos: &mut FuncCursor<'_>, target: FuncRef, data: [i64; 3]) -> Value {
    let args = data.map(|n| pos.ins().iconst(types::I32, n));
    let inst = pos.ins().call(target, &args);
    pos.func.dfg.first_result(inst)
}

fn source(case: Case, data: [[i64; 3]; 3], reads: &[Read]) -> Input {
    let mut f = Function::new();
    let ty = types::I8X16;
    let a_ty = if case == Case::Integer {
        types::I64
    } else {
        ty
    };
    f.signature.returns.extend([a_ty, ty].map(AbiParam::new));
    let [ma, mb, mc] = ["local_a", "local_b", "local_c"]
        .map(|name| marker(&mut f, name, &[types::I32; 3], Some(ty)));
    let read = marker(&mut f, "read_a", &[a_ty], None);
    let read_b = marker(&mut f, "read_b", &[ty], None);
    let observe = marker(&mut f, "read_bc", &[ty, ty], None);
    let block = f.dfg.make_block();
    let mut pos = FuncCursor::new(&mut f);
    pos.insert_block(block);
    let a = match case {
        Case::Integer => pos.ins().iconst(types::I64, 42),
        Case::Vector => {
            let bytes = pos.func.dfg.constants.insert([0u8; 16].to_vec().into());
            pos.ins().vconst(ty, bytes)
        }
        Case::Impostor => {
            let fake = marker(pos.func, "local_a", &[types::I32; 3], Some(ty));
            issue(&mut pos, fake, data[0])
        }
        _ => issue(&mut pos, ma, data[0]),
    };
    if case != Case::EarlyB {
        pos.ins().call(read, &[a]);
    }
    let (first, second) = if case == Case::SwapDefs {
        (mc, mb)
    } else {
        (mb, mc)
    };
    let b = issue(&mut pos, first, data[1]);
    if case == Case::EarlyB {
        pos.ins().call(read, &[a]);
    }
    for &role in reads {
        let (id, value) = match role {
            Read::A => (read, a),
            Read::B => (read_b, b),
        };
        pos.ins().call(id, &[value]);
    }
    if case == Case::WrongOrigin {
        pos.ins().call(read_b, &[a]);
    }
    let c = issue(&mut pos, second, data[2]);
    let pair = if case == Case::WrongRead {
        [a, c]
    } else {
        [b, c]
    };
    pos.ins().call(observe, &pair);
    let ret = if case == Case::WrongReturn {
        [b, c]
    } else {
        [a, c]
    };
    pos.ins().return_(&ret);
    Input {
        f,
        issue: [ma, mb, mc],
        read,
        read_b,
        observe,
    }
}

// Keep the source effects separate from the SSA operands used for lowering.
// Neither the generator's read list nor VCode is available to this pass.
enum Op {
    Local(Value, [u8; 3]),
    Read(Value),
    Additional(Value),
    Pair(Value, Value, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Start,
    HaveA,
    ReadA,
    HaveB,
    HaveC,
    Observed,
    Returned,
}

struct Admitted {
    ops: Vec<Op>,
    effects: Vec<Operation>,
}

fn admit(input: &Input, independent: bool) -> Result<Admitted, &'static str> {
    let f = &input.f;
    let mut blocks = f.layout.blocks();
    let block = blocks.next().ok_or("empty input")?;
    if blocks.next().is_some() || !f.dfg.block_params(block).is_empty() {
        return Err("unexpected control flow");
    }
    let mut ops = Vec::new();
    let mut origins = [None; 3];
    let mut literals = Vec::new();
    let mut locations = Vec::new();
    let mut phase = Phase::Start;
    let mut effects = Vec::new();
    for inst in f.layout.block_insts(block) {
        let args = f.dfg.inst_args(inst);
        let results = f.dfg.inst_results(inst);
        if let InstructionData::UnaryImm {
            opcode: Opcode::Iconst,
            imm,
        } = f.dfg.insts[inst]
        {
            let v = f.dfg.first_result(inst);
            if f.dfg.value_type(v) != types::I32 {
                return Err("ordinary source or operation");
            }
            if literals.len() == 3 {
                return Err("unexpected literal");
            }
            literals.push((v, imm.bits()));
            continue;
        }
        let target = match f.dfg.insts[inst] {
            InstructionData::Call {
                opcode: Opcode::Call,
                func_ref,
                ..
            } => Some(func_ref),
            _ if f.dfg.insts[inst].opcode() == Opcode::Return => None,
            _ => return Err("ordinary source or operation"),
        };
        if !literals.is_empty() && !matches!(phase, Phase::Start | Phase::ReadA | Phase::HaveB) {
            return Err("wrong effect order or pointer origin");
        }
        let (op, effect, next) = match (phase, target, args, results) {
            (Phase::Start | Phase::ReadA | Phase::HaveB, Some(id), [_, _, _], [v]) => {
                let (slot, next) = match phase {
                    Phase::Start => (0, Phase::HaveA),
                    Phase::ReadA => (1, Phase::HaveB),
                    Phase::HaveB => (2, Phase::HaveC),
                    _ => unreachable!(),
                };
                if id != input.issue[slot] || f.dfg.value_type(*v) != types::I8X16 {
                    return Err("untrusted or out-of-order local");
                }
                let [(_, local), (_, cursor), (_, byte)] = literals.as_slice() else {
                    return Err("expected three literal operands");
                };
                if !args.iter().copied().eq(literals.iter().map(|p| p.0)) {
                    return Err("unexpected literal origin");
                }
                let local = u8::try_from(*local).map_err(|_| "invalid data local")?;
                let cursor = u8::try_from(*cursor)
                    .ok()
                    .filter(|&n| n < 16)
                    .ok_or("cursor outside local")?;
                let byte = u8::try_from(*byte).map_err(|_| "invalid byte")?;
                if !(if independent {
                    matches!(local, 0 | 2 | 3)
                } else {
                    local == 0
                }) {
                    return Err("invalid data local");
                }
                if locations
                    .iter()
                    .any(|&(l, c)| l == local && (independent || c == cursor))
                {
                    return Err("aliased data locations");
                }
                locations.push((local, cursor));
                literals.clear();
                origins[slot] = Some(*v);
                let data = [local, cursor, byte];
                let effect = match slot {
                    0 => Operation::DefineA(data),
                    1 => Operation::DefineB(data),
                    _ => Operation::DefineC(data),
                };
                (Op::Local(*v, data), effect, next)
            }
            (Phase::HaveA, Some(id), [v], []) if id == input.read && Some(*v) == origins[0] => {
                (Op::Read(*v), Operation::ReadA, Phase::ReadA)
            }
            (Phase::HaveB, Some(id), [v], []) if literals.is_empty() => {
                let effect = if id == input.read && Some(*v) == origins[0] {
                    Operation::ReadA
                } else if id == input.read_b && Some(*v) == origins[1] {
                    Operation::ReadB
                } else {
                    return Err("wrong read origin");
                };
                (Op::Additional(*v), effect, Phase::HaveB)
            }
            (Phase::HaveC, Some(id), [b, c], [])
                if id == input.observe && Some(*b) == origins[1] && Some(*c) == origins[2] =>
            {
                (
                    Op::Pair(*b, *c, false),
                    Operation::ObserveBC,
                    Phase::Observed,
                )
            }
            (Phase::Observed, None, [a, c], [])
                if Some(*a) == origins[0] && Some(*c) == origins[2] =>
            {
                (Op::Pair(*a, *c, true), Operation::ReturnAC, Phase::Returned)
            }
            _ => return Err("wrong effect order or pointer origin"),
        };
        ops.push(op);
        effects.push(effect);
        phase = next;
    }
    if phase != Phase::Returned || !literals.is_empty() {
        return Err("incomplete input");
    }
    Ok(Admitted { ops, effects })
}

pub(super) fn flags() -> Flags {
    let mut settings = shared_settings::builder();
    // The temporary RISC-V ABI shell needs space for two vector results.
    settings.enable("enable_multi_ret_implicit_sret").unwrap();
    Flags::new(settings)
}

fn verify(input: &Input, flags: &Flags) -> Result<(), String> {
    crate::verify_function(&input.f, flags).map_err(|e| format!("CLIF verification: {e}"))
}

pub(super) fn controls() -> Result<String, String> {
    let flags = flags();
    for (case, reason) in [
        (Case::WrongOrigin, "wrong read origin"),
        (Case::Integer, "ordinary source or operation"),
        (Case::Vector, "ordinary source or operation"),
        (Case::Impostor, "untrusted or out-of-order local"),
        (Case::EarlyB, "wrong effect order or pointer origin"),
        (Case::WrongRead, "wrong effect order or pointer origin"),
        (Case::WrongReturn, "wrong effect order or pointer origin"),
        (Case::SwapDefs, "untrusted or out-of-order local"),
    ] {
        let input = source(case, DEFAULT, &[]);
        verify(&input, &flags)?;
        if admit(&input, false).err() != Some(reason) {
            return Err(format!("unexpected admission for {}", input.f.display()));
        }
    }
    for (field, bad, reason) in [
        (0, 1, "invalid data local"),
        (0, 2, "invalid data local"),
        (1, 16, "cursor outside local"),
        (1, -1, "cursor outside local"),
        (2, 256, "invalid byte"),
        (2, -1, "invalid byte"),
        (1, 4, "aliased data locations"),
    ] {
        let mut data = DEFAULT;
        data[0][field] = bad;
        let input = source(Case::Good, data, &[]);
        verify(&input, &flags)?;
        if admit(&input, false).err() != Some(reason) {
            return Err(format!("bad literal admitted: {data:?}"));
        }
    }
    let input = source(Case::Good, DEFAULT, &[Read::B, Read::A, Read::B, Read::A]);
    verify(&input, &flags)?;
    admit(&input, false)?;
    Ok(format!("{}", input.f.display()))
}

pub(super) fn build(
    pins: [u8; 8],
    env: MachineEnv,
    ordinary: bool,
    independent: bool,
    program: Program,
) -> Result<Capture, String> {
    if pins.iter().any(|p| !matches!(p, 0 | 6 | 8))
        || [4, 6]
            .iter()
            .any(|&i| pins[i] != 0 && pins[i] == pins[i + 1])
    {
        return Err("invalid pair constraints".into());
    }
    let input = source(
        Case::Good,
        program.data.map(|row| row.map(i64::from)),
        program.reads,
    );
    let flags = flags();
    verify(&input, &flags)?;
    let Admitted { ops, effects } = admit(&input, independent)?;
    let f = &input.f;
    let mut builder = builder(f, flags, env)?;
    let mut regs = VRegAllocator::<Inst>::with_capacity(3);
    let mut values = alloc::collections::BTreeMap::new();
    let mut lowered = Vec::new();
    let mut pins = pins.into_iter();
    for op in ops {
        let pin = if matches!(op, Op::Additional(_)) {
            0
        } else {
            pins.next().ok_or("missing constraint")?
        };
        let lookup = |v| {
            values
                .get(&v)
                .copied()
                .ok_or("missing protected definition")
        };
        let inst = match op {
            Op::Local(v, [local, cursor, byte]) => {
                let reg = regs
                    .alloc(f.dfg.value_type(v))
                    .map_err(|e| format!("{e:?}"))?
                    .only_reg()
                    .ok_or("split pointer")?;
                values.insert(v, reg);
                Inst::AnkaDef {
                    rd: Writable::from_reg(reg),
                    local,
                    cursor,
                    byte,
                    pin,
                }
            }
            Op::Read(v) if ordinary => Inst::DummyUse { reg: lookup(v)? },
            Op::Read(v) | Op::Additional(v) => Inst::AnkaRead {
                src: lookup(v)?,
                pin,
            },
            Op::Pair(a, b, exit) => Inst::AnkaPair {
                a: lookup(a)?,
                b: lookup(b)?,
                pa: pin,
                pb: pins.next().ok_or("missing pair constraint")?,
                exit,
            },
        };
        lowered.push(inst);
    }
    for inst in lowered.into_iter().rev() {
        builder.push(inst, RelSourceLoc::default());
    }
    builder.end_bb();
    Ok(Capture(builder.build(regs), Some(effects)))
}

pub(super) fn builder(
    f: &Function,
    flags: Flags,
    env: MachineEnv,
) -> Result<VCodeBuilder<Inst>, String> {
    let isa_flags = riscv_settings::Flags::new(&flags, &riscv_settings::builder());
    let backend = Riscv64Backend::new_with_flags(
        "riscv64-unknown-linux-gnu".parse().unwrap(),
        flags,
        isa_flags,
    );
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(f);
    let mut dom = DominatorTree::new();
    dom.compute(f, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(f, &cfg, &dom);
    let info = EmitInfo::new(backend.flags.clone(), backend.isa_flags.clone());
    let sigs =
        SigSet::new::<abi::Riscv64MachineDeps>(f, &backend.flags).map_err(|e| format!("{e:?}"))?;
    let abi = abi::Riscv64Callee::new(f, &backend, &backend.isa_flags, &sigs)
        .map_err(|e| format!("{e:?}"))?;
    let order = BlockLoweringOrder::new(f, &dom, &loops, &mut ControlPlane::default());
    let mut builder = VCodeBuilder::<Inst>::new(
        sigs,
        abi,
        info,
        order,
        VCodeConstants::with_capacity(0),
        VCodeBuildDirection::Backward,
        0,
    );
    builder.vcode.anka_env = Some(env);
    Ok(builder)
}
