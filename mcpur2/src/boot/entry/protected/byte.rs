//! The single-frame BA155 development profile. Guest ankald checks types
//! and guest startup compares the entire publication before requesting seal.
//! Only the bounded frame and instruction attributes enter the CPU here.
use super::*;
use crate::boot::entry::rom::Error;

const FRAME_BASE: usize = 4096 - 96;
const FP_VALUE: u64 = 0x1000 + FRAME_BASE as u64;
const READ: u32 = 0xa9080000;
const WRITE: u32 = 0xac480000;
// Offset, length and local class in the compiler's v7 manifest.
const LOCALS: [(usize, usize, usize); 7] = [
    (88, 1, 1),
    (64, 16, 3),
    (56, 8, 1),
    (48, 8, 1),
    (32, 16, 3),
    (24, 8, 1),
    (16, 8, 1),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sites([u8; 39]);

pub(crate) fn validate(image: &[u8]) -> Result<Sites, Error> {
    let bad = Error::Device;
    if image.len() != 2088 || image[..4] != 0xb0000000u32.to_le_bytes() || image[156..160] != [0; 4]
    {
        return Err(bad);
    }
    let mut fields = image[160..]
        .as_chunks::<8>()
        .0
        .iter()
        .copied()
        .map(u64::from_le_bytes);
    let mut prefix = vec![1345400887, 7, 156, 1, 0, 156, 96, 7];
    for (off, len, class) in LOCALS {
        prefix.extend([off as u64, len as u64, len as u64, class as u64]);
    }
    // Empty v7 trailers, then TC144 v1, one module at base zero, one
    // entry and two sites. The type graph is validated by the guest.
    prefix.extend([0, 0, 0, 144, 1, 1616, 1, 0, 156, 1, 2, 1272, 0, 0]);
    if !prefix.into_iter().all(|n| fields.next() == Some(n)) {
        return Err(bad);
    }
    let mut sites = Sites([0; 39]);
    for _ in 0..2 {
        let pc = usize::try_from(fields.next().ok_or(bad)?).map_err(|_| bad)?;
        let kind = fields.next().ok_or(bad)?;
        let word = match kind {
            2 => READ,
            3 => WRITE,
            _ => return Err(bad),
        };
        // Integer type reference with no extension, no args, no packet.
        if pc >= 156
            || pc % 4 != 0
            || sites.0[pc / 4] != 0
            || image[pc..pc + 4] != word.to_le_bytes()
            || fields.next() != Some(1)
            || !(0..12).all(|_| fields.next() == Some(0))
            || fields.next() != Some(u64::MAX)
        {
            return Err(bad);
        }
        sites.0[pc / 4] = kind as u8;
    }
    if sites.0[16] != 3 || sites.0[33] != 2 {
        return Err(bad);
    }
    Ok(sites)
}

fn local(p: Pointer, len: usize, class: usize) -> Result<usize, Failure> {
    let &(off, size, kind) = LOCALS.get(p.local).ok_or(Failure::Authority)?;
    if kind != class || size != len || p.position != 0 {
        return Err(Failure::Authority);
    }
    Ok(FRAME_BASE + off)
}

// Recheck live operands and backing under one exclusive borrow. In this
// profile only a stack-local scalar can supply a byte. There is no heap,
// union, cross-context mapping or writable alias to the executable.
fn checked(c: &Cpu, stack: &mut Fabric, kind: u8, word: u32) -> Result<(usize, u8), Failure> {
    if !matches!((kind, word), (2, READ) | (3, WRITE))
        || c.tagged(0)
        || c.tagged(4)
        || c.registers[4] != kind as u64
    {
        return Err(Failure::Authority);
    }
    let n = c.registers[1];
    if (kind == 2 && n != 1) || n > 255 {
        return Err(Failure::Authority);
    }
    let f = c.frame.as_ref().ok_or(Failure::Authority)?;
    let off = local(f.get(c, 2)?, 1, 1)?;
    if stack.images[0].tags[off / 8] || (kind == 2 && !stack.images[0].initialized[off]) {
        return Err(Failure::Authority);
    }
    let data = [n as u8];
    let bytes = transfer(stack, off, 1, (kind == 3).then_some(&data[..]))?;
    Ok((off, if kind == 2 { bytes[0] } else { data[0] }))
}

impl Machine {
    pub(super) fn byte_step(&mut self, mut step: Step) -> Result<Trace, Failure> {
        // verify_active and the sealed fetch already checked the mapping,
        // owner and generation. Missing attributes must never fall through.
        let kind = *self
            .text
            .byte_sites
            .as_ref()
            .and_then(|s| s.0.get(step.pc as usize / 4))
            .ok_or(Failure::Authority)?;
        let c = &mut self.user;
        let stack = self.stack.as_mut().ok_or(Failure::Stack)?;
        let word = step.word;
        let op = word >> 26;
        let rd = ((word >> 22) & 15) as usize;
        let rs = ((word >> 18) & 15) as usize;
        let mut store = None;
        if step.pc == 0 && word == 0xb0000000 && c.frame.is_none() && c.registers[SP] == 0x2000 {
            stack.images[0].initialized[FRAME_BASE..].fill(false);
            c.frame = Some(Frame {
                owner: self.context,
                generation: stack.generation(),
                parent_fp: c.registers[FP],
                kinds: [None; 6],
                spill: [None; 2],
            });
            c.registers[SP] = FP_VALUE;
            c.registers[FP] = FP_VALUE;
        } else if step.pc == 144
            && word == 0xe0000000
            && c.frame.is_none()
            && c.call_depth() == 0
            && c.registers[SP] == 0x2000
        {
            // The board's entry contract treats return from main as completion.
            self.phase = Phase::Halted;
        } else {
            let f = c.frame.as_ref().ok_or(Failure::Authority)?;
            if f.owner != self.context
                || f.generation != stack.generation()
                || c.registers[SP] != FP_VALUE
                || c.registers[FP] != FP_VALUE
            {
                return Err(Failure::Authority);
            }
            match op {
                _ if kind != 0 => {
                    let (off, value) = checked(c, stack, kind, word)?;
                    if kind == 2 {
                        c.registers[4] = value.into();
                        step.write = Some((4, value.into()));
                    } else {
                        store = Some((stack.base() + off, value.into()));
                    }
                }
                0x2d if word & 0x3fffff < 7 => c.install(
                    rd,
                    Pointer {
                        local: (word & 7) as usize,
                        position: 0,
                    },
                )?,
                0x28 | 0x29 if word & 0x3ffff == 0 => {
                    let cell = f.get(c, rs)?;
                    let off = local(cell, 16, 3)?;
                    let slot = usize::from(cell.local == 4);
                    let tags = off / 8..off / 8 + 2;
                    if op == 0x29 {
                        let p = f.get(c, rd)?;
                        let [a, b] = p.words(f.generation);
                        transfer(
                            stack,
                            off,
                            16,
                            Some(&[a.to_le_bytes(), b.to_le_bytes()].concat()),
                        )?;
                        stack.images[0].tags[tags].fill(true);
                        c.frame.as_mut().unwrap().spill[slot] = Some(p);
                        store = Some((stack.base() + off, a));
                    } else {
                        Frame::pair(rd)?;
                        let p = f.spill[slot].ok_or(Failure::Authority)?;
                        let [a, b] = p.words(f.generation);
                        if !stack.images[0].tags[tags].iter().all(|&t| t)
                            || transfer(stack, off, 16, None)?
                                != [a.to_le_bytes(), b.to_le_bytes()].concat()
                        {
                            return Err(Failure::Authority);
                        }
                        c.install(rd, p)?;
                    }
                }
                // Ordinary eight-byte temporaries keep ordinary scalar semantics.
                0x2a | 0x2b if word & 0x3ffff == 3 && rd <= 12 => {
                    let off = local(f.get(c, rs)?, 8, 1)?;
                    if op == 0x2b {
                        if c.tagged(rd) {
                            return Err(Failure::Authority);
                        }
                        transfer(stack, off, 8, Some(&c.registers[rd].to_le_bytes()))?;
                        store = Some((stack.base() + off, c.registers[rd]));
                    } else {
                        let v =
                            u64::from_le_bytes(transfer(stack, off, 8, None)?.try_into().unwrap());
                        c.clear_kind(rd);
                        c.registers[rd] = v;
                        step.write = Some((rd, v));
                    }
                }
                0x16 | 0x0a if rd <= 12 && (op == 0x16 || !c.tagged(rs)) => {
                    common::execute(c, &self.text, &mut step)?;
                    c.clear_kind(rd);
                }
                0x2e if word == 0xb8000000 && step.pc == 140 => {
                    let fp = f.parent_fp;
                    transfer(stack, FRAME_BASE, 96, Some(&[0; 96]))?;
                    c.frame = None;
                    c.registers[SP] = 0x2000;
                    c.registers[FP] = fp;
                }
                _ => return Err(Failure::Authority),
            }
        }
        if c.pc == step.pc && self.phase == Phase::User {
            c.pc += 4;
        }
        Ok(Trace {
            instruction: step,
            domain: self.user_domain(),
            store,
            after: self.phase,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DISK: &[u8] = include_bytes!("../../../../evidence/ba155.disk");
    struct Media;
    impl block::Media for Media {
        fn sectors(&self) -> u64 {
            14
        }
        fn read_sector(&mut self, lba: u64, data: &mut [u8; 512]) -> std::io::Result<usize> {
            let i = lba as usize * 512;
            data.copy_from_slice(&DISK[i..i + 512]);
            Ok(512)
        }
        fn write_sector(&mut self, _: u64, _: &[u8; 512]) -> std::io::Result<usize> {
            panic!("unexpected write")
        }
    }
    fn at(pc: u64) -> Machine {
        let mut m = DevelopmentBoard::byte_access()
            .reset(include_bytes!("../../../../evidence/ba155.rom"))
            .unwrap()
            .enter_with_media(300000, Some(&mut Media), |_| true, |_| {})
            .unwrap();
        for _ in 0..pc / 4 {
            m.step().unwrap();
        }
        assert_eq!(m.user.pc, pc);
        m
    }

    #[test]
    fn seal_checks_geometry_and_records_independent_of_order() {
        let image = &DISK[..2088];
        let valid = validate(image).unwrap();
        let mut swapped = image.to_vec();
        for i in 0..128 {
            swapped.swap(560 + i, 688 + i);
        }
        assert_eq!(validate(&swapped), Ok(valid));
        for len in 0..image.len() {
            assert_eq!(validate(&image[..len]), Err(Error::Device));
        }
        for i in (160..816).chain([0, 64, 65, 66, 67, 132, 133, 134, 135, 156]) {
            let mut bad = image.to_vec();
            bad[i] ^= 1;
            assert_eq!(validate(&bad), Err(Error::Device), "byte {i}");
        }
        let mut duplicate = image.to_vec();
        duplicate.copy_within(560..688, 688);
        assert_eq!(validate(&duplicate), Err(Error::Device));
    }

    #[test]
    fn no_publication_on_stale_grant_tag_or_operand() {
        for pc in [64, 132] {
            let mut m = at(pc);
            let user = m.user.clone();
            let stack = m.stack.clone();
            let text = m.text.clone();
            for case in 0..16 {
                m.user = user.clone();
                m.stack = stack.clone();
                m.text = text.clone();
                m.phase = Phase::User;
                let c = &mut m.user;
                let s = m.stack.as_mut().unwrap();
                match case {
                    0 => s.images[0].tags[(FRAME_BASE + 88) / 8] = true,
                    1 => s.revoke(),
                    2 => s.generation += 1,
                    3 => s.owner = None,
                    4 => c.registers[2] ^= 1,
                    5 => c.registers[3] ^= 1,
                    6 => c
                        .install(
                            2,
                            Pointer {
                                local: 0,
                                position: 1,
                            },
                        )
                        .unwrap(),
                    7 => c
                        .install(
                            2,
                            Pointer {
                                local: 1,
                                position: 0,
                            },
                        )
                        .unwrap(),
                    8 => c
                        .install(
                            2,
                            Pointer {
                                local: 4,
                                position: 0,
                            },
                        )
                        .unwrap(),
                    9 => {
                        c.frame.as_mut().unwrap().kinds[0] = Some(Pointer {
                            local: 0,
                            position: 0,
                        })
                    }
                    10 => {
                        c.frame.as_mut().unwrap().kinds[2] = Some(Pointer {
                            local: 0,
                            position: 0,
                        })
                    }
                    11 => {
                        // Keep the numeric pair consistent with its stale frame.
                        // Only the current backing generation can reject it.
                        c.frame.as_mut().unwrap().generation += 1;
                        c.install(
                            2,
                            Pointer {
                                local: 0,
                                position: 0,
                            },
                        )
                        .unwrap();
                    }
                    12 => m.text.byte_sites = None,
                    13 => m.text.byte_sites.as_mut().unwrap().0[pc as usize / 4] = 0,
                    14 => m.text.destroy(),
                    _ => s.sealed = true,
                }
                let before = c.clone();
                let memory = s.clone();
                assert!(m.step().is_err(), "pc {pc} case {case}");
                assert_eq!(m.user, before);
                assert_eq!(m.stack.as_ref().unwrap(), &memory);
            }
        }
    }

    #[test]
    fn byte_boundaries_and_ordinary_access_are_distinct() {
        let mut m = at(64);
        let c = &mut m.user;
        let stack = m.stack.as_mut().unwrap();
        for v in [0, 127, 128, 255] {
            c.registers[1] = v;
            c.registers[4] = 3;
            assert_eq!(checked(c, stack, 3, WRITE).unwrap().1, v as u8);
            c.registers[1] = 1;
            c.registers[4] = 2;
            assert_eq!(checked(c, stack, 2, READ).unwrap().1, v as u8);
        }
        for value in [256, u64::MAX] {
            c.registers[1] = value;
            c.registers[4] = 3;
            assert_eq!(checked(c, stack, 3, WRITE), Err(Failure::Authority));
        }
        // Exercise the very same encoding on an unmarked legacy board.
        // PWRITE stores its low byte without the checked-site ABI.
        let mut legacy = include_bytes!("../../../../evidence/fabric.rom").to_vec();
        let start = legacy.len() - 56;
        legacy[start + 12..start + 16].copy_from_slice(&WRITE.to_le_bytes());
        legacy[start + 16..start + 20].copy_from_slice(&READ.to_le_bytes());
        let (_, mut old) = DevelopmentBoard {
            devices: 31,
            ..Default::default()
        }
        .reset(&legacy)
        .unwrap()
        .enter(64)
        .unwrap();
        old.step().unwrap();
        old.step().unwrap();
        old.user.registers[1] = 298;
        old.step().unwrap();
        old.step().unwrap();
        assert_eq!(old.user.registers[4], 42);
        assert_eq!(old.stack.unwrap().images[0].data[BASE], 42);
    }
}
