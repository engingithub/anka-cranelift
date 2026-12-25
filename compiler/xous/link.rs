//! Link the actual compiler outputs through the protected guest ankald.
use super::{ankald_bridge, module, Frame};
use anka::anka64::isa::{decode, disassemble, Asm64};
use std::{fs, path::PathBuf};

#[test]
fn link_xous_abort() {
    let root = PathBuf::from(std::env::var_os("ANKA_PAL_LINK").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut a = Asm64::new();
    a.pframe(0);
    a.call(0);
    a.punframe();
    a.ret();
    let main = module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("abort_internal", 4)],
    )
    .unwrap();
    fs::write(root.join("main.aom"), &main).unwrap();
    for name in ["original", "changed"] {
        let dir = root.join(name);
        let leaf = fs::read(dir.join("abort_internal.aom")).unwrap();
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        assert_eq!((image.entry, image.code_size), (0, 44));
        let mut listing = String::new();
        for (pc, word) in image.bytes[..image.code_size as usize]
            .chunks_exact(4)
            .enumerate()
        {
            let ins = decode(u32::from_le_bytes(word.try_into().unwrap()));
            assert!(!ins.is_illegal());
            listing += &format!("{:04x} {:08x} {}\n", pc * 4, ins.raw, disassemble(&ins));
        }
        fs::write(dir.join("user.asm"), listing).unwrap();
        fs::write(dir.join("user.bin"), image.bytes).unwrap();
    }
}
