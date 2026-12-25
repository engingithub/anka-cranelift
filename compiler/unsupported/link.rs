use super::{Frame, ankald_bridge, fallback::params, typed_module};
use anka::anka64::isa::{Asm64, decode, disassemble};
use std::{fs, path::PathBuf};

#[test]
fn link_fallback() {
    let root = PathBuf::from(std::env::var_os("ANKA_FALLBACK_DIR").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    for file in fs::read_dir(&root).unwrap() {
        let path = file.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("aom") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        if !params(name).is_empty() {
            a.plocal(2, 0);
            a.pwrite(8, 2, 8);
            a.plocal(6, 2);
            a.pwrite(9, 6, 8);
            a.pread(4, 6, 8);
            a.movi(0, 0);
        }
        let site = (a.here() * 4) as u64;
        a.call(0);
        a.punframe();
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(name, site)],
            &[],
            params(name),
        )
        .unwrap();
        let leaf = fs::read(&path).unwrap();
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        assert_eq!(image.entry, 0);
        let size = image.code_size;
        let mut asm = String::new();
        for (i, word) in image.bytes[..size as usize].chunks_exact(4).enumerate() {
            let ins = decode(u32::from_le_bytes(word.try_into().unwrap()));
            assert!(!ins.is_illegal());
            asm += &format!("{:04x} {:08x} {}\n", i * 4, ins.raw, disassemble(&ins));
        }
        fs::write(dir.join("main.aom"), main).unwrap();
        fs::write(dir.join("user.asm"), asm).unwrap();
        fs::write(dir.join("user.bin"), image.bytes).unwrap();
    }
}
