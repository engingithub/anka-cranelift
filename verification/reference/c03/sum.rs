//! One scalar value survives a second imported call in a private data local.
use super::*;
use anka::anka64::{
    desc::Sem,
    isa::{decode, R10, SP},
};
use regalloc2::{
    OperandKind::{Def, Use},
    ProgPoint,
};

const NAMES: [&str; 2] = ["read_first", "read_second"];

// Admit only a save between the calls and a restore between CALL and ADD.
// Ion chooses the temporary. It must be distinct from the second result.
fn spill(frame: &Frame, out: &Output) -> Result<(u32, u8), String> {
    let [(save, Edit::Move { from, to: slot }), (load, Edit::Move { from: source, to })] =
        out.edits.as_slice()
    else {
        return Err("expected exactly one scalar spill and reload".into());
    };
    let r0 = Allocation::reg(PReg::new(0, RegClass::Int));
    let temp = to.as_reg().ok_or("expected a scalar reload register")?;
    if out.num_spillslots != 1
        || *save != ProgPoint::before(Inst::new(1))
        || *load != ProgPoint::before(Inst::new(2))
        || *from != r0
        || slot != source
        || temp.class() != RegClass::Int
        || !(1..=5).contains(&temp.hw_enc())
        || out.inst_allocs(Inst::new(2)) != [*to, r0, r0]
    {
        return Err("invalid spill timing, slot or ADD operands".into());
    }
    let local = frame.scalar_slot(slot.as_stack().ok_or("missing scalar slot")?.index())?;
    Ok((local, temp.hw_enc() as u8))
}

fn compile(frame: &Frame) -> Result<(Vec<u8>, u8), String> {
    use caller::ScalarOp;
    let capture = caller::lower_sum(crate::machine(), NAMES[0], NAMES[1])?;
    let (f, ops) = capture.decode()?;
    let mut ctx = regalloc2::Ctx::default();
    let out = crate::allocate_in(f, &mut ctx)?;
    if f.spillslot_size(RegClass::Int) != 1 || !f.is_ret(Inst::new(3)) {
        return Err("invalid sum ABI".into());
    }
    let (local, temp) = spill(frame, out)?;
    let mut asm = Asm64::new();
    asm.pframe(0);
    let mut calls = Vec::new();
    let r0 = Allocation::reg(PReg::new(0, RegClass::Int));
    for (i, op) in ops.into_iter().enumerate() {
        let at = Inst::new(i);
        let (kinds, clobbers): (&[_], _) = match op {
            ScalarOp::CallInt0(_) => (&[Def], call_clobbers()),
            ScalarOp::Add => (&[Use, Use, Def], PRegSet::empty()),
            ScalarOp::Return => (&[Use], PRegSet::empty()),
            _ => return Err("unexpected immediate in sum".into()),
        };
        let operands = f.inst_operands(at);
        if f.inst_clobbers(at) != clobbers
            || !operands.iter().map(|o| o.kind()).eq(kinds.iter().copied())
        {
            return Err("sum operand or clobber mismatch".into());
        }
        for (j, operand) in operands.iter().enumerate() {
            let constraint = if i == 2 && j == 0 {
                OperandConstraint::Reg
            } else {
                OperandConstraint::FixedReg(PReg::new(0, RegClass::Int))
            };
            if operand.constraint() != constraint
                || (constraint != OperandConstraint::Reg && out.inst_allocs(at)[j] != r0)
            {
                return Err("sum register assignment mismatch".into());
            }
        }
        match op {
            ScalarOp::CallInt0(name) => {
                if i == 1 {
                    asm.plocal(R10, local);
                    asm.pwrite(R0, R10, 8);
                }
                calls.push((name, asm.here() as u64 * 4));
                asm.call(0);
            }
            ScalarOp::Add => {
                // The callee may have overwritten the scratch address.
                asm.plocal(R10, local);
                asm.pread(temp, R10, 8);
                asm.add(R0, temp, R0);
            }
            ScalarOp::Return => {
                asm.punframe();
                asm.ret();
            }
            _ => unreachable!(),
        }
    }
    let object = module(&asm.to_bytes(), frame, "main", &calls)?;
    // Mutate actual Ion edits after emission to check fail-closed replay.
    let mut invalid = ctx.output;
    invalid.edits[1].0 = ProgPoint::before(Inst::new(1));
    if spill(frame, &invalid).is_ok() {
        return Err("early reload accepted".into());
    }
    invalid.edits[1].0 = ProgPoint::before(Inst::new(2));
    let Edit::Move { to, .. } = &mut invalid.edits[1].1;
    *to = r0;
    if spill(frame, &invalid).is_ok() {
        return Err("reload over second result accepted".into());
    }
    Ok((object, temp))
}

struct Sum<'a> {
    frame: &'a Frame,
    children: [&'a Guest; 2],
    expected: [ResultBytes; 2],
    temp: u8,
}

impl Sum<'_> {
    // Independent Asm64 control. Fix the reload to R1 and compute both
    // displacements directly, without using Ion, AOM or ankald.
    fn direct(&self) -> Result<u64, String> {
        let mut asm = Asm64::new();
        asm.pframe(0);
        asm.call(9);
        asm.plocal(R10, 0);
        asm.pwrite(R0, R10, 8);
        asm.call(6 + (self.children[0].code.len() / 4) as i32);
        asm.plocal(R10, 0);
        asm.pread(R1, R10, 8);
        asm.add(R0, R1, R0);
        asm.punframe();
        asm.ret();
        let mut code = asm.to_bytes();
        let stop = code.len() as u64 - 4;
        let mut ends = vec![code.len() as u64];
        for (i, guest) in self.children.iter().enumerate() {
            let mut entry = Asm64::new();
            entry.pframe((i + 1) as u32);
            code.extend(entry.to_bytes());
            code.extend_from_slice(&guest.code[4..]);
            ends.push(code.len() as u64);
        }
        let top = self.frame.stack_top() + self.frame.size_bytes();
        let mut kernel = boot_image(&code, &self.frame.frame_metadata(&ends)?, top)?;
        let core = &mut kernel.processes[0].core;
        for _ in 0..code.len() / 4 - 1 {
            if !matches!(core.step(&mut kernel.fabric), StepResult::Continue) {
                return Err(format!("direct sum failed at {}", core.pc));
            }
        }
        if core.pc != stop
            || core.r[SP as usize] != top
            || core.frame_observation().map(|s| s.1) != Some(0)
        {
            return Err("direct sum did not retire".into());
        }
        Ok(core.r[R0 as usize])
    }

    fn execute(
        &self,
        image: &AnkaldLinkedImage,
        bases: [u64; 3],
        ends: &[u64],
        reference: u64,
    ) -> Result<(), String> {
        let [main, left, right] = bases;
        let size = ends[2];
        let lit = size.next_multiple_of(8);
        let metadata = self.frame.frame_metadata(ends)?;
        if image.entry != main
            || image.code_size != size
            || image.lit_start != lit
            || image.bytes.get(lit as usize..) != Some(metadata.as_slice())
        {
            return Err("wrong sum entry or frame layout".into());
        }
        let insn = |pc: u64| {
            decode(u32::from_le_bytes(
                image.bytes[pc as usize..pc as usize + 4]
                    .try_into()
                    .unwrap(),
            ))
        };
        if (0..size)
            .step_by(4)
            .any(|pc| insn(pc).desc.semantics == Sem::Nop)
        {
            return Err("unexpected sum NOP".into());
        }
        for (offset, op, reg) in [
            (8, Sem::PointerWrite, R0),
            (20, Sem::PointerRead, self.temp),
        ] {
            let addr = insn(main + offset);
            let access = insn(main + offset + 4);
            if addr.desc.semantics != Sem::PointerLocal
                || addr.rd != R10
                || addr.imm != 0
                || access.desc.semantics != op
                || access.rd != reg
                || access.rs1 != R10
                || access.raw & 3 != 3
            {
                return Err("expected a fresh local address and full-width scalar access".into());
            }
        }
        let top = self.frame.stack_top() + self.frame.size_bytes();
        let mut kernel = boot_linked(top, image)?;
        let core = &mut kernel.processes[0].core;
        let fabric = &mut kernel.fabric;
        if core.pc != main {
            return Err("wrong sum start".into());
        }
        advance(core, fabric, main + 4)?;
        for (i, target) in [left, right].into_iter().enumerate() {
            let site = main + [4, 16][i];
            let call = insn(site);
            if core.pc != site
                || call.desc.semantics != Sem::Call
                || site as i64 + 4 * call.imm != target as i64
            {
                return Err(format!("wrong CALL relocation {i}"));
            }
            advance(core, fabric, target)?;
            let result = step_guest(self.children[i], self.frame.layout, true, core, fabric)?;
            advance(core, fabric, site + 4)?;
            if result != self.expected[i]
                || core.r[R0 as usize] != result.c
                || core.r[SP as usize] != self.frame.stack_top()
                || core.frame_observation().map(|s| s.1) != Some(1)
            {
                return Err(format!("wrong return or frame after CALL {i}"));
            }
            advance(core, fabric, site + 8)?;
            advance(core, fabric, site + 12)?;
        }
        let [a, b] = self.expected.each_ref().map(|r| r.c);
        if core.r[self.temp as usize] != a || core.r[R0 as usize] != b {
            return Err("lost call result before ADD".into());
        }
        advance(core, fabric, main + 32)?;
        advance(core, fabric, main + 36)?;
        if core.r[R0 as usize] != reference
            || reference != a + b
            || core.r[SP as usize] != top
            || core.frame_observation().map(|s| s.1) != Some(0)
        {
            return Err("sum or final frame mismatch".into());
        }
        Ok(())
    }
}

pub(super) fn check(
    linker: &[u8],
    frame: &Frame,
    children: [&Guest; 2],
    expected: [ResultBytes; 2],
) -> Result<(), String> {
    let (main, temp) = compile(frame)?;
    let first = module(&children[0].code, frame, NAMES[0], &[])?;
    let second = module(&children[1].code, frame, NAMES[1], &[])?;
    let objects = [&main, &first, &second];
    let sum = Sum {
        frame,
        children,
        expected,
        temp,
    };
    let reference = sum.direct()?;
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut bases = [0; 3];
        let mut pc = 0;
        let mut ends = Vec::new();
        for i in order {
            bases[i] = pc;
            let parsed = AomModule::parse(objects[i]).map_err(|e| format!("sum module: {e:?}"))?;
            pc += parsed.header.code_size;
            ends.push(pc);
        }
        let image = ankald_bridge::link_sum(linker, order.map(|i| objects[i].as_slice()))?;
        sum.execute(&image, bases, &ends, reference)?;
    }
    println!("PASS: two CALL relocations, scalar R0 -> local 0 -> R{temp}, {} + {} = {reference}, direct and all six link orders retired",sum.expected[0].c,sum.expected[1].c);
    for (file, data) in [
        ("sum.aom", main),
        ("first.aom", first),
        ("second.aom", second),
    ] {
        std::fs::write(file, data).map_err(|e| e.to_string())?;
    }
    Ok(())
}
