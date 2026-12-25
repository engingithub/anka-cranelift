use super::{ankald_bridge, typed_module, Frame};
use anka::anka64::{
    aom::AomModule,
    isa::{decode, disassemble, Asm64},
};
use std::{fs, path::PathBuf};

#[test]
fn link_rs02() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS02_DIR").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    for entry in fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("leaf.aom").is_file() {
            continue;
        }
        let leaf = fs::read(dir.join("leaf.aom")).unwrap();
        let object = AomModule::parse(&leaf).unwrap();
        assert_eq!(object.symbols.len(), 1);
        let export = &object.symbols[0];
        assert!(export.is_export());
        let params = &export.parameter_types;
        assert!(matches!(params.as_slice(), [1] | [1, 1, 1]));
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(10, 0);
        a.pwrite(8, 10, 8);
        a.pread(0, 10, 8);
        if params.len() == 3 {
            a.pwrite(9, 10, 8);
            a.pread(1, 10, 8);
            a.movi(2, 73);
        }
        let site = (a.here() * 4) as u64;
        a.call(0);
        a.punframe();
        a.ret();
        let main = typed_module(
            &a.to_bytes(),
            &Frame::independent(),
            "main",
            &[(&export.name, site)],
            &[],
            params,
        )
        .unwrap();
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        assert_eq!(image.entry, 0);
        let n = image.code_size as usize;
        assert_eq!(n, a.here() as usize * 4 + object.code.len());
        let mut listing = String::new();
        for (index, bytes) in image.bytes[..n].chunks_exact(4).enumerate() {
            let ins = decode(u32::from_le_bytes(bytes.try_into().unwrap()));
            assert!(!ins.is_illegal());
            listing += &format!("{:04x} {:08x} {}\n", index * 4, ins.raw, disassemble(&ins));
        }
        fs::write(dir.join("user.bin"), image.bytes).unwrap();
        fs::write(dir.join("user.asm"), listing).unwrap();
        fs::write(dir.join("main.aom"), main).unwrap();
    }
}
