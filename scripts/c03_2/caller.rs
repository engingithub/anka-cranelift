//! Add an immediate or a second external int(void) result to a call result.
use super::*;
use crate::ir::{ExtFuncData, ExternalName, InstructionData, Opcode, Signature};
use regalloc2::PRegSet;

pub(crate) fn result_reg() -> Reg {
    Reg::from(PReg::new(0, RegClass::Int))
}

pub(crate) fn clobbers() -> PRegSet {
    // R0 is the fixed result, not an additional clobber. The only other
    // allocatable lanes are R1-R5 and the two indivisible pointer pairs.
    let mut set = PRegSet::empty();
    for n in 1..6 {
        set.add(PReg::new(n, RegClass::Int));
    }
    for n in [6, 8] {
        set.add(PReg::new(n, RegClass::Vector));
    }
    set
}

enum Rhs<T> {
    Immediate(i32),
    Call(T),
}

fn source(name: &str, rhs: Rhs<&str>, ty: Type, wrong_return: bool) -> Function {
    let mut f = Function::new();
    f.signature.returns.push(AbiParam::new(ty));
    let sig = f.signature.clone();
    let signature = f.import_signature(sig);
    let mut import = |name: &str| {
        f.import_function(ExtFuncData {
            name: ExternalName::testcase(name),
            signature,
            colocated: false,
            patchable: false,
        })
    };
    let target = import(name);
    let other = match rhs {
        Rhs::Immediate(n) => Rhs::Immediate(n),
        Rhs::Call(name) => Rhs::Call(import(name)),
    };
    let block = f.dfg.make_block();
    let mut pos = FuncCursor::new(&mut f);
    pos.insert_block(block);
    let call = pos.ins().call(target, &[]);
    let value = pos.func.dfg.first_result(call);
    let operand = match other {
        Rhs::Immediate(n) => pos.ins().iconst(ty, i64::from(n)),
        Rhs::Call(target) => {
            let second = pos.ins().call(target, &[]);
            pos.func.dfg.first_result(second)
        }
    };
    let sum = pos.ins().iadd(value, operand);
    pos.ins().return_(&[if wrong_return { value } else { sum }]);
    f
}

struct Import {
    name: String,
    target: u32,
}

struct Contract {
    first: Import,
    rhs: Rhs<Import>,
}

fn admit(f: &Function) -> Result<Contract, String> {
    let mut signature = Signature::new(f.signature.call_conv);
    signature.returns.push(AbiParam::new(types::I64));
    if f.signature != signature {
        return Err("expected int(void) caller".into());
    }
    let mut blocks = f.layout.blocks();
    let block = blocks.next().ok_or("missing caller entry")?;
    if blocks.next().is_some() || !f.dfg.block_params(block).is_empty() {
        return Err("caller control flow".into());
    }
    let insts: Vec<_> = f.layout.block_insts(block).collect();
    let [call, operand, add, ret] = insts[..] else {
        return Err("unexpected caller length".into());
    };
    let import = |call: crate::ir::Inst| -> Result<Import, String> {
        let InstructionData::Call {
            opcode: Opcode::Call,
            func_ref,
            ..
        } = f.dfg.insts[call]
        else {
            return Err("expected direct call".into());
        };
        let ext = &f.dfg.ext_funcs[func_ref];
        if f.dfg.signatures[ext.signature] != signature
            || ext.patchable
            || ext.colocated
            || !f.dfg.inst_args(call).is_empty()
        {
            return Err("expected external int(void) import".into());
        }
        let ExternalName::TestCase(name) = &ext.name else {
            return Err("unnamed import".into());
        };
        let name = core::str::from_utf8(name.raw()).map_err(|_| "bad import name")?;
        if name.is_empty()
            || name.len() > 63
            || name == "main"
            || !name
                .bytes()
                .enumerate()
                .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
        {
            return Err("invalid external symbol".into());
        }
        Ok(Import {
            name: name.into(),
            target: func_ref.as_u32(),
        })
    };
    let first = import(call)?;
    let rhs = if let InstructionData::UnaryImm {
        opcode: Opcode::Iconst,
        imm,
    } = f.dfg.insts[operand]
    {
        if !(-131072..=131071).contains(&imm.bits()) {
            return Err("ADDI immediate out of range".into());
        }
        Rhs::Immediate(imm.bits() as i32)
    } else {
        let second = import(operand)?;
        if first.name == second.name {
            return Err("expected distinct imports".into());
        }
        Rhs::Call(second)
    };
    if f.dfg.insts[add].opcode() != Opcode::Iadd
        || f.dfg.inst_args(add) != [f.dfg.first_result(call), f.dfg.first_result(operand)]
        || f.dfg.insts[ret].opcode() != Opcode::Return
        || f.dfg.inst_args(ret) != [f.dfg.first_result(add)]
    {
        return Err("caller SSA origin mismatch".into());
    }
    Ok(Contract { first, rhs })
}

/// Operations decoded from finalized caller instructions.
pub enum ScalarOp<'a> {
    /// External function verified to take no parameters and return i64.
    CallInt0(&'a str),
    /// Add a signed immediate to the call result.
    AddImm(i32),
    /// Add the two independently returned values.
    Add,
    /// Return the sum in R0.
    Return,
}

/// Finalized scalar VCode and its separately admitted source contract.
pub struct Caller(VCode<Inst>, Contract);

impl Caller {
    /// Only expose a caller whose finalized instructions match the verified CLIF.
    pub fn decode(&self) -> Result<(&impl regalloc2::Function, Vec<ScalarOp<'_>>), String> {
        use ScalarOp::*;
        let [
            Inst::AnkaCall { rd, target },
            body @ ..,
            Inst::AnkaReturn { src: ret },
        ] = &self.0.insts[..]
        else {
            return Err("invalid caller stream".into());
        };
        if *target != self.1.first.target || *ret == rd.to_reg() {
            return Err("invalid first call or return".into());
        }
        let mut ops = vec![CallInt0(self.1.first.name.as_str())];
        match (&self.1.rhs, body) {
            (Rhs::Immediate(n), [Inst::AnkaAddImm { rd: sum, src, imm }])
                if imm == n && *src == rd.to_reg() && *ret == sum.to_reg() =>
            {
                ops.push(AddImm(*imm))
            }
            (
                Rhs::Call(second),
                [
                    Inst::AnkaCall { rd: other, target },
                    Inst::AnkaAdd { rd: sum, lhs, rhs },
                ],
            ) if *target == second.target
                && *lhs == rd.to_reg()
                && *rhs == other.to_reg()
                && lhs != rhs
                && *ret == sum.to_reg()
                && ret != rhs =>
            {
                ops.extend([CallInt0(&second.name), Add]);
            }
            _ => return Err("caller VCode differs from CLIF".into()),
        }
        ops.push(Return);
        Ok((&self.0, ops))
    }
}

/// Verify and lower one call plus a signed immediate.
pub fn lower(env: MachineEnv, name: &str, delta: i64) -> Result<Caller, String> {
    let imm = i32::try_from(delta).map_err(|_| "invalid immediate")?;
    build(env, source(name, Rhs::Immediate(imm), types::I64, false))
}

/// Verify and lower the sum of two distinct imported calls.
pub fn lower_sum(env: MachineEnv, first: &str, second: &str) -> Result<Caller, String> {
    build(env, source(first, Rhs::Call(second), types::I64, false))
}

fn build(env: MachineEnv, f: Function) -> Result<Caller, String> {
    let flags = protected::flags();
    crate::verify_function(&f, &flags).map_err(|e| format!("caller CLIF: {e}"))?;
    let contract = admit(&f)?;
    let mut builder = protected::builder(&f, flags, env)?;
    let mut regs = VRegAllocator::<Inst>::with_capacity(3);
    let mut fresh = || {
        regs.alloc(types::I64)
            .map_err(|e| format!("{e:?}"))?
            .only_reg()
            .ok_or_else(|| String::from("split scalar"))
    };
    let value = fresh()?;
    let sum = fresh()?;
    builder.push(Inst::AnkaReturn { src: sum }, RelSourceLoc::default());
    let emit_call = |reg, target| Inst::AnkaCall {
        rd: Writable::from_reg(reg),
        target,
    };
    match &contract.rhs {
        Rhs::Immediate(imm) => builder.push(
            Inst::AnkaAddImm {
                rd: Writable::from_reg(sum),
                src: value,
                imm: *imm,
            },
            RelSourceLoc::default(),
        ),
        Rhs::Call(import) => {
            let rhs = fresh()?;
            builder.push(
                Inst::AnkaAdd {
                    rd: Writable::from_reg(sum),
                    lhs: value,
                    rhs,
                },
                RelSourceLoc::default(),
            );
            builder.push(emit_call(rhs, import.target), RelSourceLoc::default());
        }
    }
    builder.push(
        emit_call(value, contract.first.target),
        RelSourceLoc::default(),
    );
    builder.end_bb();
    Ok(Caller(builder.build(regs), contract))
}

/// Verifier-valid callers outside the supported ABI and corrupted VCode.
pub fn controls(env: MachineEnv) -> Result<(), String> {
    let mut wrong_abi = source("other", Rhs::Immediate(1), types::I64, false);
    let (_, external) = wrong_abi.dfg.ext_funcs.iter_mut().next().unwrap();
    external.colocated = true;
    for f in [
        source("dup", Rhs::Call("dup"), types::I64, false),
        source("first", Rhs::Call("second"), types::I64, true),
        wrong_abi,
        source("other", Rhs::Immediate(1), types::I32, false),
        source("other", Rhs::Immediate(1), types::I64, true),
        source("other", Rhs::Immediate(131072), types::I64, false),
        source("main", Rhs::Immediate(1), types::I64, false),
    ] {
        crate::verify_function(&f, &protected::flags())
            .map_err(|e| format!("invalid caller control: {e}"))?;
        if admit(&f).is_ok() {
            return Err("unsupported CLIF caller admitted".into());
        }
    }
    let mut sum = lower_sum(env.clone(), "left", "right")?;
    sum.0.insts.swap(0, 1);
    if sum.decode().is_ok() {
        return Err("reordered calls admitted".into());
    }
    sum.0.insts.swap(0, 1);
    if let Inst::AnkaAdd { lhs, rhs, .. } = &mut sum.0.insts[2] {
        *lhs = *rhs;
    }
    if sum.decode().is_ok() {
        return Err("duplicated second result admitted".into());
    }
    let mut caller = lower(env, "other", -3)?;
    if let Inst::AnkaCall { target, .. } = &mut caller.0.insts[0] {
        *target += 1;
    }
    if caller.decode().is_ok() {
        return Err("changed import admitted".into());
    }
    if let Inst::AnkaCall { target, .. } = &mut caller.0.insts[0] {
        *target -= 1;
    }
    if let Inst::AnkaAddImm { imm, .. } = &mut caller.0.insts[1] {
        *imm += 1;
    }
    if caller.decode().is_ok() {
        return Err("changed addend admitted".into());
    }
    Ok(())
}

/// Allocation-only witness. Keep a scalar and a protected pair live across
/// the second call. These synthetic operations never authorize guest emission.
pub fn live_across(env: MachineEnv) -> Result<impl regalloc2::Function, String> {
    let f = source("other", Rhs::Immediate(1), types::I64, false);
    let flags = protected::flags();
    crate::verify_function(&f, &flags).map_err(|e| format!("CLIF: {e}"))?;
    let target = admit(&f)?.first.target;
    let mut builder = protected::builder(&f, flags, env)?;
    let mut regs = VRegAllocator::<Inst>::with_capacity(3);
    let mut fresh = |ty| {
        regs.alloc(ty)
            .map_err(|e| format!("{e:?}"))?
            .only_reg()
            .ok_or_else(|| String::from("split value"))
    };
    let first = fresh(types::I64)?;
    let second = fresh(types::I64)?;
    let ptr = fresh(types::I8X16)?;
    for inst in [
        Inst::AnkaReturn { src: first },
        Inst::AnkaRead { src: ptr, pin: 0 },
        Inst::AnkaCall {
            rd: Writable::from_reg(second),
            target,
        },
        Inst::AnkaDef {
            rd: Writable::from_reg(ptr),
            pin: 0,
            local: 0,
            cursor: 0,
            byte: 0,
        },
        Inst::AnkaCall {
            rd: Writable::from_reg(first),
            target,
        },
    ] {
        builder.push(inst, RelSourceLoc::default());
    }
    builder.end_bb();
    Ok(builder.build(regs))
}
