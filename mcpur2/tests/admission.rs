use mcpur2::boot::entry::{
    block::{Media, SECTOR},
    rom::Error,
    DevelopmentBoard, Machine, Phase, Trace,
};
use std::io;
const ROM: &[u8] = include_bytes!("../evidence/admit.rom");
const DISK: &[u8] = include_bytes!("../evidence/admit.disk");
struct Disk<'a>(&'a [u8]);
impl Media for Disk<'_> {
    fn sectors(&self) -> u64 {
        self.0.len().div_ceil(SECTOR) as u64
    }
    fn read_sector(&mut self, lba: u64, data: &mut [u8; SECTOR]) -> io::Result<usize> {
        let i = lba as usize * SECTOR;
        let n = SECTOR.min(self.0.len().saturating_sub(i));
        if n > 0 {
            data[..n].copy_from_slice(&self.0[i..i + n]);
        }
        Ok(n)
    }
    fn write_sector(&mut self, _: u64, _: &[u8; SECTOR]) -> io::Result<usize> {
        panic!("admission wrote media")
    }
}
fn boot(rom: &[u8], disk: &[u8], observe: impl FnMut(Trace)) -> Result<Machine, Error> {
    DevelopmentBoard::admission().reset(rom)?.enter_with_media(
        200000,
        Some(&mut Disk(disk)),
        |_| true,
        observe,
    )
}
#[test]
fn linker_runs_and_init_executes_its_resolved_import() {
    let mut seal = 0;
    let mut calls = 0;
    let mut stores = vec![];
    let mut m = boot(ROM, DISK, |t| {
        if t.instruction.word >> 26 == 0x32 {
            calls += 1;
        }
        if let Some((addr, v)) = t.store {
            if addr == 0x9de8 {
                assert!(calls > 10);
                assert_eq!(v, 168);
                seal += 1;
            }
            if addr == 0x9058 {
                assert_eq!(seal, 1);
            }
            if (0x10000..0x10090).contains(&addr) {
                stores.push((addr, v));
            }
        }
    })
    .unwrap();
    assert_eq!(seal, 1);
    for pair in [
        (0x10018, 3864),
        (0x10060, 1048576),
        (0x10068, 1048576),
        (0x10078, 10000000),
    ] {
        assert!(stores.contains(&pair));
    }
    let mut pcs = vec![];
    let mut result = None;
    for _ in 0..1000 {
        if m.phase() == Phase::Halted {
            break;
        }
        m.deliver_pending().unwrap();
        let parent = m.context_slot() == 0 && m.phase() == Phase::User;
        let t = m.step().unwrap();
        m.drain_tx(|_| true);
        if parent {
            let i = t.instruction;
            let pc = i.pc as usize;
            assert_eq!(i.word.to_le_bytes(), DISK[2048 + pc..2052 + pc]);
            pcs.push(pc);
            if let Some((0, v)) = i.write {
                result = Some(v);
            }
        }
    }
    assert_eq!(m.phase(), Phase::Halted);
    assert_eq!(result, Some(42));
    assert!(pcs.windows(6).any(|w| w == [68, 152, 156, 160, 164, 72]));
}
fn deny(rom: &[u8], disk: &[u8], why: Error) {
    let result = boot(rom, disk, |t| {
        assert!(!matches!(t.store, Some((0x9de8 | 0x9058 | 0x9010, _))))
    });
    assert_eq!(result.err(), Some(why));
}
#[test]
fn stale_torn_or_substituted_files_never_seal() {
    for off in [0, 1024, 2048, 2216, 2568, 2608, 3071] {
        let mut disk = DISK.to_vec();
        disk[off] ^= 1;
        deny(ROM, &disk, Error::Halted);
    }
    deny(ROM, &DISK[..3071], Error::Halted);
    assert!(DevelopmentBoard::storage().reset(ROM).is_err());
    assert!(DevelopmentBoard::admission()
        .reset(include_bytes!("../evidence/storage-verify.rom"))
        .is_err());
}
fn matched(offset: usize, value: u64) -> (Vec<u8>, Vec<u8>) {
    let mut rom = ROM.to_vec();
    let mut disk = DISK.to_vec();
    disk[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    let at = rom.len() - disk.len();
    rom[at..].copy_from_slice(&disk);
    (rom, disk)
}
#[test]
fn pinned_but_invalid_candidates_reach_guest_validation() {
    // Change both copies so the publication equality check passes. Import
    // return type, frame version, expected output, linked metadata and entry.
    for (off, v) in [
        (264 + 152 + 192 + 112, 2),
        (264 + 8, 6),
        (2048, 0),
        (2216, 0),
        (2608, 4),
    ] {
        let (rom, disk) = matched(off, v);
        let mut linked = false;
        let result = boot(&rom, &disk, |t| {
            linked |= t.instruction.word >> 26 == 0x32;
            assert!(!matches!(t.store, Some((0x9de8 | 0x9058 | 0x9010, _))));
        });
        assert!(linked);
        assert_eq!(result.err(), Some(Error::Halted), "offset {off}");
    }
}
#[test]
fn pinned_policy_bounds_execution() {
    let (rom, disk) = matched(2672, 1);
    deny(&rom, &disk, Error::Budget);
    for (off, v) in [(2664, 0), (2680, 65536), (2688, 65536), (2704, u64::MAX)] {
        let (rom, disk) = matched(off, v);
        deny(&rom, &disk, Error::Device);
    }
    let (rom, disk) = matched(2640, 128);
    deny(&rom, &disk, Error::Halted);
    let (rom, disk) = matched(2648, 0);
    deny(&rom, &disk, Error::Halted);
}

#[test]
fn skipping_seal_cannot_allocate_from_the_board_placeholder() {
    let mut rom = ROM.to_vec();
    let seal = 0x84840de8u32.to_le_bytes();
    let pc = rom.windows(4).position(|w| w == seal).unwrap();
    // Replace ST with MOVI. The next grant allocation has no sealed source.
    rom[pc..pc + 4].copy_from_slice(&0x58800101u32.to_le_bytes());
    deny(&rom, DISK, Error::Device);
}

#[test]
fn linker_cannot_overwrite_its_published_input() {
    let mut rom = ROM.to_vec();
    let code = u64::from_le_bytes(rom[8..16].try_into().unwrap()) as usize;
    let linker = u64::from_le_bytes(DISK[2712..2720].try_into().unwrap()) as usize;
    let start = 176 + code - linker;
    let call = u32::from_le_bytes(rom[start..start + 4].try_into().unwrap());
    let main = start + 4 * (call as usize & 0x3fffff);
    // At entry R8 holds the control address. ST R0,[R8+512] must fault.
    rom[main..main + 4].copy_from_slice(&0x84200200u32.to_le_bytes());
    deny(&rom, DISK, Error::Device);
}

const BYTE_ROM: &[u8] = include_bytes!("../evidence/ba155.rom");
const BYTE_DISK: &[u8] = include_bytes!("../evidence/ba155.disk");

fn byte_boot(rom: &[u8], disk: &[u8], observe: impl FnMut(Trace)) -> Result<Machine, Error> {
    DevelopmentBoard::byte_access()
        .reset(rom)?
        .enter_with_media(300000, Some(&mut Disk(disk)), |_| true, observe)
}

#[test]
fn actual_anka_byte_fixture_links_and_returns_255_without_a_user_trap() {
    let mut seals = vec![];
    let mut m = byte_boot(BYTE_ROM, BYTE_DISK, |t| {
        if let Some((0x9de8, size)) = t.store {
            seals.push(size);
        }
    })
    .unwrap();
    assert_eq!(seals, [156]);
    let mut result = None;
    for pc in (0..=144).step_by(4) {
        assert_eq!(m.phase(), Phase::User);
        let t = m.step().unwrap();
        assert_eq!(t.instruction.pc, pc as u64);
        assert_eq!(t.instruction.word.to_le_bytes(), BYTE_DISK[pc..pc + 4]);
        assert_ne!(t.instruction.word >> 26, 57);
        match pc {
            64 => assert_eq!(t.store, Some((0x7ff8, 255))),
            132 => assert_eq!(t.instruction.write, Some((4, 255))),
            136 => result = t.instruction.write,
            _ => {}
        }
    }
    assert_eq!(result, Some((0, 255)));
    assert_eq!(m.phase(), Phase::Halted);
    assert!(m.user_stack().unwrap()[4000..].iter().all(|&b| b == 0));
}

#[test]
fn byte_profile_is_explicit_and_short_aom_never_launches() {
    assert!(DevelopmentBoard::admission().reset(BYTE_ROM).is_err());
    assert!(DevelopmentBoard::byte_access().reset(ROM).is_err());
    for disk in [&BYTE_DISK[..7167], &BYTE_DISK[..3072]] {
        assert_eq!(
            byte_boot(BYTE_ROM, disk, |t| assert_ne!(t.after, Phase::User)).err(),
            Some(Error::Halted)
        );
    }
}

fn byte_pair(disk: &[u8]) -> Vec<u8> {
    let mut rom = BYTE_ROM.to_vec();
    let base = rom.len() - disk.len();
    rom[base..].copy_from_slice(disk);
    rom
}

#[test]
fn guest_linker_refuses_malformed_byte_sites_even_with_matching_firmware() {
    // Mutate the original AOM and the expected linked file in lockstep.
    // The guest must reject the input before the MMIO seal request.
    for (pc, delta) in [
        (132, 1),
        (64, 4),
        (560, 1),
        (568, 1),
        (576, 1),
        (584, 1),
        (672, 1),
        (680, 1),
        (688, 196),
    ] {
        let mut disk = BYTE_DISK.to_vec();
        let source = 3072 + 112 + pc;
        disk[pc] ^= delta;
        disk[source] ^= delta;
        let mut status = None;
        let result = byte_boot(&byte_pair(&disk), &disk, |t| {
            if let Some((0x10030, v)) = t.store {
                status = Some(v);
            }
            assert!(!matches!(t.store, Some((0x9de8 | 0x9058 | 0x9010, _))));
        });
        assert_eq!(result.err(), Some(Error::Halted), "offset {pc}");
        assert!(
            !matches!(status, None | Some(0 | u64::MAX)),
            "linker did not reject {pc}"
        );
    }
}

#[test]
fn runtime_rechecks_live_abi_after_successful_link() {
    // Change argument construction in both images, preserving the marked
    // words and metadata. These pass the linker and fault at the operation.
    for (pc, replacement, fault) in [
        (16, 0x59000100u32, 64),
        (28, 0x59000002, 64),
        (84, 0x59000002, 132),
        (96, 0x59000003, 132),
    ] {
        let mut disk = BYTE_DISK.to_vec();
        for base in [0, 3072 + 112] {
            disk[base + pc..base + pc + 4].copy_from_slice(&replacement.to_le_bytes());
        }
        let mut m = byte_boot(&byte_pair(&disk), &disk, |_| {}).unwrap();
        for _ in 0..fault / 4 {
            m.step().unwrap();
        }
        let before = m.user_stack().unwrap().to_vec();
        assert_eq!(m.active().unwrap().0.pc, fault);
        assert_eq!(
            m.step().err(),
            Some(mcpur2::boot::entry::Failure::Authority)
        );
        assert_eq!(before, m.user_stack().unwrap());
    }
}
