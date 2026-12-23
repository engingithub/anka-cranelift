//! Scalar instructions shared by ROM reset, user mode and service.
//! The caller selects a fixed code and stack bank. Privileged operations
//! (including launch and event MMIO) stay in the mode-specific decoder.
use super::*;

const LR: usize = 14;
const MAX_CALLS: usize = 64;

pub(super) fn address(cpu: &Cpu, word: u32) -> Option<u64> {
    let base = cpu.registers[((word >> 18) & 15) as usize];
    base.checked_add_signed((((word << 14) as i32) >> 14) as i64)
}

pub(super) fn kernel_stack_op(cpu: &Cpu, word: u32) -> bool {
    matches!(word >> 26, 0x20 | 0x21)
        && address(cpu, word).is_some_and(|a| (STACK_BASE..super::super::STACK_TOP).contains(&a))
}

pub(super) fn memory_word(
    cpu: &mut Cpu,
    f: &mut Fabric,
    base: u64,
    step: &mut Step,
) -> Result<Option<(usize, u64)>, Failure> {
    let word = step.word;
    let rd = ((word >> 22) & 15) as usize;
    let off = address(cpu, word)
        .and_then(|a| a.checked_sub(base))
        .filter(|n| n & 7 == 0)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(Failure::Stack)?;
    let write = word >> 26 == 0x21;
    let access = if write { Access::Write } else { Access::Read };
    // All current stack and data grants are fixed at generation one.
    let t = f
        .issue(Port::Cpu, 1, access, off, 8)
        .map_err(|_| Failure::Stack)?;
    let physical = f.prepare(t).map_err(|_| Failure::Stack)?;
    let store = if write {
        let v = cpu.registers[rd];
        f.finish(t, Some(&v.to_le_bytes()))
            .map_err(|_| Failure::Stack)?;
        Some((physical, v))
    } else {
        let bytes = f.finish(t, None).map_err(|_| Failure::Stack)?;
        let v = u64::from_le_bytes(bytes.try_into().map_err(|_| Failure::Stack)?);
        cpu.registers[rd] = v;
        step.write = Some((rd, v));
        None
    };
    cpu.pc += 4;
    Ok(store)
}

pub(super) fn execute(cpu: &mut Cpu, code: &Fabric, step: &mut Step) -> Result<(), Failure> {
    let word = step.word;
    let rd = ((word >> 22) & 15) as usize;
    let lhs = cpu.registers[((word >> 18) & 15) as usize];
    let rhs = cpu.registers[((word >> 14) & 15) as usize];
    let imm = (((word << 14) as i32) >> 14) as i64 as u64;
    let op = word >> 26;
    let mut next = cpu.pc + 4;
    let mut write = None;
    let target = |pc: u64| {
        let offset = usize::try_from(pc).map_err(|_| Failure::Destination)?;
        if pc & 3 != 0 {
            return Err(Failure::Destination);
        }
        code.preflight(Port::Cpu, code.generation(), Access::Fetch, offset, 4)
            .map_err(|_| Failure::Destination)?;
        Ok(pc)
    };
    match op {
        0x10 | 0x16 => {
            *step = cpu.scalar(*step).map_err(Failure::User)?;
            return Ok(());
        }
        0x0a => write = Some((rd, lhs)),
        0x18 => {
            let sum = (lhs as i64)
                .checked_add(rhs as i64)
                .ok_or(Failure::Overflow)?;
            write = Some((rd, sum as u64));
        }
        0x02 | 0x09 | 0x11 | 0x15 => {
            let rhs = if op == 0x09 || op == 0x02 { rhs } else { imm };
            let result = lhs.wrapping_sub(rhs);
            cpu.flags = Flags {
                z: result == 0,
                n: (result as i64) < 0,
                c: lhs >= rhs,
                v: (lhs as i64).checked_sub(rhs as i64).is_none(),
            };
            if op == 0x11 || op == 0x02 {
                write = Some((rd, result));
            }
        }
        0x30 | 0x32 => {
            let call = op == 0x32;
            let taken = match (call, rd) {
                (true, 0) | (false, 15) => true,
                (false, 0) => cpu.flags.z,
                (false, 1) => !cpu.flags.z,
                (false, 9) => cpu.flags.c && !cpu.flags.z,
                _ => return Err(Failure::Handler(word)),
            };
            if taken {
                let offset = (((word << 10) as i32) >> 10) as i64;
                let dest = target(
                    cpu.pc
                        .checked_add_signed(offset * 4)
                        .ok_or(Failure::Destination)?,
                )?;
                if call {
                    // Only the CPU owns this LIFO. Its fixed code bank moves
                    // with the entire CPU on a process exchange.
                    target(next)?;
                    if cpu.returns.len() >= MAX_CALLS {
                        return Err(Failure::Exhausted);
                    }
                    cpu.returns.push((next, code.generation()));
                    write = Some((LR, next));
                }
                next = dest;
            }
        }
        0x38 if word == 0xe0000000 => {
            let &(pc, generation) = cpu.returns.last().ok_or(Failure::Authority)?;
            if cpu.registers[LR] != pc || generation != code.generation() {
                return Err(Failure::Authority);
            }
            next = target(pc)?;
            cpu.returns.pop();
        }
        _ => return Err(Failure::Handler(word)),
    }
    if let Some((r, v)) = write {
        cpu.registers[r] = v;
    }
    step.write = write;
    cpu.pc = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(word: u32, why: Failure, setup: impl FnOnce(&mut Cpu)) {
        let mut code = Fabric::sealed_code(&[word.to_le_bytes(), [0; 4]].concat()).unwrap();
        let mut c = Cpu::new(0, 1);
        setup(&mut c);
        let mut s = c.fetch(&mut code).unwrap();
        let before = c.clone();
        assert_eq!(execute(&mut c, &code, &mut s), Err(why));
        assert_eq!(before, c);
        assert_eq!(s.write, None);
    }

    #[test]
    fn denied_control_is_atomic() {
        for word in [0xc8000002, 0xc83fffff, 0xc0000002] {
            rejected(word, Failure::Destination, |c| c.flags.z = true);
        }
        for word in [0xc8400000, 0xe0000001, 0xffff_ffff, 0xc0800000] {
            rejected(word, Failure::Handler(word), |_| {});
        }
        rejected(0xc8000001, Failure::Exhausted, |c| {
            c.returns = vec![(4, 1); 64]
        });
        rejected(0xe0000000, Failure::Authority, |_| {});
        // A branchable address still cannot replace the most recent return.
        for (lr, generation, why) in [
            (0, 1, Failure::Authority),
            (4, 2, Failure::Authority),
            (8, 1, Failure::Destination),
            (2, 1, Failure::Destination),
        ] {
            rejected(0xe0000000, why, |c| {
                c.registers[LR] = lr;
                c.returns.push((if lr == 0 { 4 } else { lr }, generation));
            });
        }
        // Valid target but the return PC would fall outside the code bank.
        let mut code = Fabric::sealed_code(&0xc8000000u32.to_le_bytes()).unwrap();
        let mut c = Cpu::new(0, 1);
        let mut step = c.fetch(&mut code).unwrap();
        let before = c.clone();
        assert_eq!(execute(&mut c, &code, &mut step), Err(Failure::Destination));
        assert_eq!(c, before);
    }

    #[test]
    fn checked_add_preserves_state_on_overflow() {
        for (a, b) in [(i64::MAX, 1i64), (i64::MIN, -1)] {
            rejected(0x61150000, Failure::Overflow, |c| {
                c.registers[5] = a as u64;
                c.registers[4] = b as u64;
                c.flags.z = true;
            });
        }
    }

    #[test]
    fn stack_wrap_alignment_and_extent() {
        for (base, disp) in [
            (u64::MAX, 1u32),
            (0, 0x3ffff),
            (0x1001, 0),
            (0x2000, 0),
            (0xff8, 0),
        ] {
            for op in [0x80040000u32, 0x84040000] {
                let mut code = Fabric::sealed_code(&(op | disp).to_le_bytes()).unwrap();
                let mut c = Cpu::new(0, 1);
                c.registers[1] = base;
                let mut s = c.fetch(&mut code).unwrap();
                let before = c.clone();
                let mut data = user_stack(0xaa);
                let old = data.images().clone();
                assert_eq!(
                    memory_word(&mut c, &mut data, 0x1000, &mut s),
                    Err(Failure::Stack)
                );
                assert_eq!(before, c);
                assert_eq!(data.images(), &old);
                assert!(ready(&data));
            }
        }
    }
}
