use super::{ankald_bridge, typed_module, Frame};
use anka::anka64::{
    aom::AomModule,
    isa::{decode, disassemble, Asm64, Cond},
    os::{SYS_FREE, SYS_MALLOC},
};
use std::{fs, path::PathBuf};

fn listing(code: &[u8], base: usize) -> String {
    let mut text = String::new();
    for (i, w) in code.chunks_exact(4).enumerate() {
        let d = decode(u32::from_le_bytes(w.try_into().unwrap()));
        assert!(!d.is_illegal());
        text += &format!("{:04x} {:08x} {}\n", base + 4 * i, d.raw, disassemble(&d));
    }
    text
}

// Launch one sealed job. The supervisor selects both the operation and
// the per-job live-cell quota. Unknown requests stop without an ERET.
fn supervisor(limit: i32) -> Vec<u8> {
    let mut a = Asm64::new();
    a.movi(12, 0x5000);
    a.movi(0, 1);
    a.st(0, 12, 28 * 8);
    assert_eq!(a.here() * 4, 12);
    a.movi(12, 0x5000);
    a.ld(0, 12, 0);
    a.cmpi(0, SYS_MALLOC as i32);
    a.bcc(Cond::Ne, 3);
    a.movi(1, 1);
    a.bcc(Cond::Al, 5);
    a.cmpi(0, SYS_FREE as i32);
    a.bcc(Cond::Eq, 2);
    a.halt();
    a.movi(1, 2);
    a.st(1, 12, 29 * 8);
    a.movi(1, limit);
    a.st(1, 12, 30 * 8);
    a.eret();
    a.to_bytes()
}

#[test]
fn link_rs03() {
    let dir = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap());
    let leaf = fs::read(dir.join("heap.aom")).unwrap();
    let object = AomModule::parse(&leaf).unwrap();
    assert_eq!(object.symbols.len(), 1);
    let export = &object.symbols[0];
    assert!(export.is_export());
    assert_eq!(export.parameter_types, [1]);
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 0);
    a.pwrite(9, 2, 8);
    a.pread(0, 2, 8);
    let site = (a.here() * 4) as u64;
    a.call(0);
    a.punframe();
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::fixture(),
        "main",
        &[(&export.name, site)],
        &[],
        &[1],
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
    assert_eq!(image.entry, 0);
    let n = image.code_size as usize;
    assert_eq!(n, object.code.len() + a.to_bytes().len());
    fs::write(dir.join("main.aom"), main).unwrap();
    fs::write(dir.join("user.asm"), listing(&image.bytes[..n], 0)).unwrap();
    fs::write(dir.join("user.bin"), image.bytes).unwrap();
    for limit in 0..=2 {
        let rom = supervisor(limit);
        fs::write(dir.join(format!("quota{limit}.asm")), listing(&rom, 0x4000)).unwrap();
        fs::write(dir.join(format!("quota{limit}.bin")), rom).unwrap();
    }
}
