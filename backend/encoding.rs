//! Encode only the protected edits. Offsets here are relative to the
//! edit stream, never guest PCs. Synthetic instructions have no encoding.
use crate::plan::{Instruction, Step, SCRATCH, SLOT};
use anka::anka64::{
    desc::Sem,
    isa::{decode, disassemble, Asm64},
};

fn edits(plan: &[Step]) -> impl Iterator<Item = &Instruction> {
    plan.iter().filter_map(|step| match step {
        Step::Protected(inst) => Some(inst),
        Step::Original(_) => None,
    })
}

pub(super) fn assemble(plan: &[Step]) -> Result<Vec<u8>, String> {
    use Instruction::*;
    let mut asm = Asm64::new();
    for inst in edits(plan) {
        // Pair starts are constrained by plan::Pair. Guard the remaining
        // fields before calling Asm64's asserting methods.
        match *inst {
            Pmov { dst, src } => asm.pmov(dst.start(), src.start()),
            Plocal {
                dst: SCRATCH,
                index: index @ (SLOT..=5),
            } => asm.plocal(SCRATCH, index),
            Pstore {
                src,
                address: SCRATCH,
                disp: 0,
            } => asm.pstore(src.start(), SCRATCH, 0),
            Pload {
                dst,
                address: SCRATCH,
                disp: 0,
            } => asm.pload(dst.start(), SCRATCH, 0),
            _ => return Err(format!("unsupported C02 operand in {inst}")),
        }
    }
    let bytes = asm.to_bytes();
    verify(plan, &bytes)?;
    Ok(bytes)
}

// Compare the decoder's semantic operation and fields directly with the
// plan. PSTORE carries the value source in rd and the address in rs1.
pub(super) fn verify(plan: &[Step], bytes: &[u8]) -> Result<(), String> {
    use Instruction::*;
    let expected = edits(plan).count() * 4;
    if expected == 0 {
        return Err("empty protected edit plan".into());
    }
    if bytes.len() != expected {
        return Err(format!(
            "expected {expected} edit bytes, got {}",
            bytes.len()
        ));
    }
    for (i, (inst, chunk)) in edits(plan).zip(bytes.as_chunks::<4>().0.iter()).enumerate() {
        let word = u32::from_le_bytes(*chunk);
        let decoded = decode(word);
        if decoded.is_illegal() {
            return Err(format!(
                "illegal word {word:#010x} at edit {i}, expected {inst}"
            ));
        }
        let expected = match *inst {
            Pmov { dst, src } => (Sem::PointerMove, dst.start(), src.start(), 0),
            Plocal { dst, index } => (Sem::PointerLocal, dst, 0, i64::from(index)),
            Pstore { src, address, disp } => {
                (Sem::PointerStore, src.start(), address, i64::from(disp))
            }
            Pload { dst, address, disp } => {
                (Sem::PointerLoad, dst.start(), address, i64::from(disp))
            }
        };
        if (decoded.desc.semantics, decoded.rd, decoded.rs1, decoded.imm) != expected {
            return Err(format!(
                "edit {i}: expected {inst}, decoded {} ({word:#010x})",
                disassemble(&decoded)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{allocate, plan, Operand, Pressure, VReg, LOW, PTR};

    fn fixture() -> Vec<Step> {
        let (f, out) = allocate(Pressure::new()).unwrap();
        plan::lower(&f, &out, &plan::Frame::fixture()).unwrap()
    }

    #[test]
    fn default_plan_matches_little_endian_fixture() {
        let bytes = assemble(&fixture()).unwrap();
        assert_eq!(
            bytes,
            [
                0, 0, 0x18, 0x9a, // PMOV R8,R6
                1, 0, 0x80, 0xb6, // PLOCAL R10,1
                0, 0, 0x28, 0xa6, // PSTORE R8,R10,0
                1, 0, 0x80, 0xb6, // PLOCAL R10,1
                0, 0, 0x28, 0xa2, // PLOAD R8,R10,0
            ]
        );
    }

    #[test]
    fn alternate_pair_reloads_into_r6() {
        let mut input = Pressure::new();
        let b = VReg::new(1, PTR);
        input.0[2].1[0] = Operand::reg_fixed_def(b, LOW);
        input.0[4].1[0] = Operand::reg_fixed_use(b, LOW);
        let (f, out) = allocate(input).unwrap();
        let alt = plan::lower(&f, &out, &plan::Frame::fixture()).unwrap();
        let bytes = assemble(&alt).unwrap();
        assert_eq!(&bytes[16..], &[0, 0, 0xa8, 0xa1]);
        assert!(verify(&fixture(), &bytes).unwrap_err().contains("edit 4"));
    }

    #[test]
    fn detects_every_single_bit_change() {
        let plan = fixture();
        let mut bytes = assemble(&plan).unwrap();
        for bit in 0..bytes.len() * 8 {
            bytes[bit / 8] ^= 1 << (bit % 8);
            assert!(verify(&plan, &bytes).is_err(), "accepted changed bit {bit}");
            bytes[bit / 8] ^= 1 << (bit % 8);
        }
    }

    #[test]
    fn rejects_missing_partial_extra_and_reordered_words() {
        let plan = fixture();
        let mut bytes = assemble(&plan).unwrap();
        assert!(assemble(&[]).is_err());
        for n in 0..bytes.len() {
            assert!(verify(&plan, &bytes[..n]).is_err());
        }
        bytes.extend_from_within(0..4);
        assert!(verify(&plan, &bytes).is_err());
        bytes.truncate(20);
        bytes[4..12].rotate_left(4);
        assert!(verify(&plan, &bytes).unwrap_err().contains("edit 1"));
    }

    #[test]
    fn rejects_invalid_operands_before_asm64() {
        let mut plan = fixture();
        for step in &mut plan {
            if let Step::Protected(Instruction::Pstore { disp, .. }) = step {
                *disp = 16;
            }
        }
        assert!(assemble(&plan).unwrap_err().contains("PSTORE"));
        for (dst, index) in [(11, 1), (10, 0), (10, u32::MAX)] {
            let invalid = Step::Protected(Instruction::Plocal { dst, index });
            assert!(assemble(&[invalid]).unwrap_err().contains("PLOCAL"));
        }
    }
}
