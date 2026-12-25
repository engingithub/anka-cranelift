use super::{
    ankald_bridge,
    stdout::{NAME, PARAMS},
    typed_module, Frame,
};
use anka::anka64::{
    aom::AomModule,
    isa::{decode, disassemble, Asm64},
};
use std::{fs, path::PathBuf};

#[test]
fn link_xous_stdout() {
    let out = PathBuf::from(std::env::var_os("ANKA_STDOUT_DIR").unwrap());
    let leaf = fs::read(out.join("stdout_write.aom")).unwrap();
    let parsed = AomModule::parse(&leaf).unwrap();
    assert_eq!(parsed.symbols[0].parameter_types, PARAMS);
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 0);
    a.pwrite(8, 2, 8);
    a.padd(2, 2, 9);
    let site = (a.here() * 4) as u64;
    a.call(0);
    // The board checks that the caller can still recover its original word.
    a.plocal(2, 0);
    a.pread(10, 2, 8);
    a.punframe();
    a.ret();
    let main = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(NAME, site)],
        &[],
        PARAMS,
    )
    .unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
    assert_eq!((image.entry, image.code_size, image.lit_start), (0, 76, 80));
    let mut listing = String::new();
    for (pc, word) in image.bytes[..76].chunks_exact(4).enumerate() {
        let ins = decode(u32::from_le_bytes(word.try_into().unwrap()));
        assert!(!ins.is_illegal());
        listing += &format!("{:04x} {:08x} {}\n", pc * 4, ins.raw, disassemble(&ins));
    }
    fs::write(out.join("main.aom"), main).unwrap();
    fs::write(out.join("user.bin"), image.bytes).unwrap();
    fs::write(out.join("user.asm"), listing).unwrap();
}
