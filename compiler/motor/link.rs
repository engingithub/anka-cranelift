use super::{ankald_bridge, typed_module, Frame};
use anka::anka64::isa::{decode, disassemble, Asm64};
use std::{fs, path::PathBuf};

#[test]
fn link_motor_terminal() {
    let root = PathBuf::from(std::env::var_os("ANKA_MOTOR_DIR").unwrap());
    let exit = if std::env::var_os("ANKA_PAL_DIR").is_some() {
        "exit"
    } else {
        "motor_exit"
    };
    let linker = ankald_bridge::bootstrap().unwrap();
    for (name, params, size) in [(exit, &[1u64][..], 64), ("abort_internal", &[][..], 44)] {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        let mut a = Asm64::new();
        a.pframe(0);
        if name == exit {
            a.plocal(2, 0);
            a.pwrite(8, 2, 4);
            a.pread(0, 2, 4);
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
            params,
        )
        .unwrap();
        let leaf = fs::read(root.join(format!("{name}.aom"))).unwrap();
        let image = ankald_bridge::link_pair(&linker, &main, &leaf).unwrap();
        assert_eq!((image.entry, image.code_size), (0, size));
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
