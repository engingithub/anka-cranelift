//! Build two bounded root directories. Only Anka64 LD/ST instructions
//! in startup may transfer their contents to a device.
use super::*;
use anka::anka64::isa::{R10, R11, R12, R3, R7, R8, R9};

const SECTOR: usize = 512;
const ARCHIVE: i32 = 0x9100 + 176;
const PORT: i32 = 0x9dd0;

#[derive(Clone, Copy, PartialEq)]
pub enum Boot {
    Install,
    Upgrade,
    Verify,
}

pub fn archive(linker: &[u8], cc2: &[u8]) -> Vec<u8> {
    use anka::anka64::dev_compiler::compile_c_to_aom_stage3;
    let library = include_str!("../../../anka/userspace/lib/string.c");
    let mut out = Vec::new();
    for (version, name) in [(1u64, "anka_sorder"), (2, "anka_sfold")] {
        let signature = format!("int {name}(");
        let mut found = library.lines().filter(|l| l.starts_with(&signature));
        let source = format!("{}\n", found.next().unwrap());
        assert!(found.next().is_none() && source.ends_with("}\n"));
        let module = compile_c_to_aom_stage3(cc2, source.as_bytes()).unwrap();
        let image = run_ankald(linker, &[&module.bytes], name).unwrap();
        let base = (version - 1) * 3;
        let mut dir = b"ANKAFS01".to_vec();
        words(&mut dir, &[version, 2, image.entry]);
        for (index, (path, data)) in [
            ("src/lib.c", source.as_bytes()),
            ("bin/lib", &image.bytes[..image.code_size as usize]),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(!data.is_empty() && data.len() <= SECTOR);
            dir.extend_from_slice(path.as_bytes());
            dir.resize(32 + 32 * index + 16, 0);
            words(&mut dir, &[base + index as u64, data.len() as u64]);
            out.extend_from_slice(data);
            out.resize(out.len().next_multiple_of(SECTOR), 0);
            println!(
                "v{version} {path} {} bytes at LBA {}",
                data.len(),
                base + index as u64
            );
        }
        // A short prefix of a fresh directory cannot commit a slot.
        dir.resize(SECTOR - 1, 0);
        dir.push(0xa5);
        out.extend(dir);
    }
    out
}

pub(super) fn require_eq(a: &mut Asm64) {
    a.bcc(Cond::Eq, 2);
    a.halt();
}

pub(super) fn transfer(a: &mut Asm64, lba: i32, write: bool) {
    a.movi(R2, lba * 2 + i32::from(write));
    a.st(R2, R12, 8);
    a.ld(R2, R12, 16);
    a.cmpi(R2, SECTOR as i32);
    require_eq(a);
}

// Only this small supervisor loop knows how to stage or compare a
// sector. No host filename, copy callback or hidden host checksum.
pub(super) fn sector(a: &mut Asm64, lba: i32, write: bool) {
    a.movi(
        R10,
        if lba < 6 {
            ARCHIVE + lba * SECTOR as i32
        } else {
            0xb000 + (lba - 6) * 512
        },
    );
    a.movi(R11, 0x9e00);
    a.movi(R9, SECTOR as i32);
    let again = a.here();
    a.ld(R2, R10, 0);
    if write {
        a.st(R2, R11, 0);
    } else {
        a.ld(R3, R11, 0);
        a.cmp(R2, R3);
        require_eq(a);
    }
    a.addi(R10, R10, 8);
    a.addi(R11, R11, 8);
    a.subi(R9, R9, 8);
    a.bcc(Cond::Ne, again - a.here());
    if write {
        transfer(a, lba, true);
    }
}

fn mount(a: &mut Asm64, base: i32) {
    transfer(a, base + 2, false);
    sector(a, base + 2, false);
    // Use the two validated directory records to issue the file reads.
    a.ld(R7, R12, 48 + 48);
    a.ld(R8, R12, 48 + 80);
    for (index, reg) in [(0, R7), (1, R8)] {
        a.addv(R2, reg, reg);
        a.st(R2, R12, 8);
        a.ld(R2, R12, 16);
        a.cmpi(R2, SECTOR as i32);
        require_eq(a);
        sector(a, base + index, false);
    }
}

fn publish(a: &mut Asm64, base: i32) {
    if base != 0 {
        mount(a, 0);
    }
    for lba in base..base + 2 {
        sector(a, lba, true);
        transfer(a, lba, false);
        sector(a, lba, false);
    }
    sector(a, base + 2, true);
}

pub fn startup(a: &mut Asm64, mode: Boot) {
    a.movi(R12, PORT);
    a.ld(R2, R12, 0);
    a.cmpi(R2, 6);
    require_eq(a);
    let base = if mode == Boot::Install { 0 } else { 3 };
    if mode == Boot::Install {
        // Never silently mount the older slot over a published upgrade.
        transfer(a, 5, false);
        a.ld(R2, R12, 48 + 504);
        a.cmpi(R2, 0);
        require_eq(a);
    }
    if mode != Boot::Verify {
        transfer(a, base + 2, false);
        a.ld(R2, R12, 48 + 504);
        a.cmpi(R2, 0);
        let mut measure = Asm64::new();
        publish(&mut measure, base);
        a.bcc(Cond::Ne, measure.here() + 1);
        publish(a, base);
    }
    mount(a, base);
    console_write(a, if base == 0 { b"fs1\n" } else { b"fs2\n" });
    a.ld(R1, 6, 96); // restore launch port after UART
}
