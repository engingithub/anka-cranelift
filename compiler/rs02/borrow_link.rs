use super::ankald_bridge;
use anka::anka64::{
    aom::AomModule,
    isa::{decode, disassemble},
};
use std::{fs, path::PathBuf};

#[test]
fn link_rs021() {
    let root = PathBuf::from(std::env::var_os("ANKA_RS02_DIR").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    let dir = root.join("borrow");
    let main = fs::read(dir.join("main.aom")).unwrap();
    let leaf = fs::read(dir.join("read.aom")).unwrap();
    link(&linker, &dir, &main, &leaf);

    if std::env::var_os("ANKA_RS03_DIR").is_some() {
        for units in [1, 4] {
            let dir = root.join(format!("cargo-{units}"));
            let main = fs::read(dir.join("libconsumer-0.aom")).unwrap();
            let caller = AomModule::parse(&main).unwrap();
            let import = &caller.symbols[1].name;
            let mut matches = Vec::new();
            for i in 0..2 {
                let member = fs::read(dir.join(format!("libhelper-{i}.aom"))).unwrap();
                let obj = AomModule::parse(&member).unwrap();
                assert_eq!(obj.symbols.len(), 1);
                assert!(obj.symbols[0].is_export());
                if obj.symbols[0].name == *import {
                    matches.push(member);
                } else {
                    assert_eq!(obj.symbols[0].parameter_types, [1, 1, 1]);
                }
            }
            assert_eq!(matches.len(), 1);
            link(&linker, &dir, &main, &matches[0]);
        }
    }
}

fn link(linker: &[u8], dir: &std::path::Path, main: &[u8], leaf: &[u8]) {
    let caller = AomModule::parse(main).unwrap();
    let reader = AomModule::parse(leaf).unwrap();
    assert_eq!(caller.symbols.len(), 2);
    assert!(caller.symbols[0].is_export());
    assert_eq!(caller.symbols[0].name, "main");
    assert_eq!(caller.symbols[1].parameter_types, [1001]);
    assert_eq!(reader.symbols.len(), 1);
    assert!(reader.symbols[0].is_export());
    assert_eq!(reader.symbols[0].name, caller.symbols[1].name);
    assert_eq!(reader.symbols[0].parameter_types, [1001]);
    let image = ankald_bridge::link_pair(linker, main, leaf).unwrap();
    assert_eq!(image.entry, 0);
    let n = image.code_size as usize;
    assert_eq!(n, caller.code.len() + reader.code.len());
    let mut listing = String::new();
    for (index, bytes) in image.bytes[..n].chunks_exact(4).enumerate() {
        let ins = decode(u32::from_le_bytes(bytes.try_into().unwrap()));
        assert!(!ins.is_illegal());
        listing += &format!("{:04x} {:08x} {}\n", index * 4, ins.raw, disassemble(&ins));
    }
    fs::write(dir.join("user.bin"), image.bytes).unwrap();
    fs::write(dir.join("user.asm"), listing).unwrap();
}
