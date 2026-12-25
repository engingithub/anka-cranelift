use super::ankald_bridge;
use anka::anka64::{
    isa::{decode, disassemble, Asm64, Cond},
    os::SYS_EXIT,
};
use std::{fs, path::PathBuf};

fn listing(code: &[u8], base: usize) -> String {
    let mut listing = String::new();
    for (i, word) in code.chunks_exact(4).enumerate() {
        let ins = decode(u32::from_le_bytes(word.try_into().unwrap()));
        assert!(!ins.is_illegal());
        listing += &format!(
            "{:04x} {:08x} {}\n",
            base + i * 4,
            ins.raw,
            disassemble(&ins)
        );
    }
    listing
}

#[test]
fn link_pal_guest() {
    let out = PathBuf::from(std::env::var_os("ANKA_GUEST_DIR").unwrap());
    let linker = ankald_bridge::bootstrap().unwrap();
    let main = fs::read(out.join("main.aom")).unwrap();
    let stdout = fs::read(out.join("stdout_write.aom")).unwrap();
    let image = ankald_bridge::link_pair(&linker, &main, &stdout).unwrap();
    assert_eq!(
        (image.entry, image.code_size, image.lit_start),
        (0, 152, 152)
    );
    fs::write(
        out.join("user.asm"),
        listing(&image.bytes[..image.code_size as usize], 0),
    )
    .unwrap();
    fs::write(out.join("user.bin"), image.bytes).unwrap();

    // Keep reset and the PC-relative K3 vector intact. Prefix the vector
    // with the protected SYS_EXIT arm from os.rs. The only job never resumes.
    let k3 = fs::read(std::env::var_os("ANKA_K3_KERNEL").unwrap()).unwrap();
    let mut a = Asm64::new();
    a.movi(12, 0x5000);
    a.ld(0, 12, 0);
    a.cmpi(0, SYS_EXIT as i32);
    a.bcc(Cond::Ne, 14); // existing K3 dispatch
    a.ld(2, 12, 48); // kinds[0]
    a.cmpi(2, 0);
    a.bcc(Cond::Ne, 11);
    a.ld(1, 12, 8); // words[R1]
    a.st(1, 12, 4088); // terminal status, last private supervisor word
    a.ld(0, 12, 4088);
    // Distinct terminal PCs make exit 0, exit 1 and other statuses
    // observable on the unmodified board, which prints only STOP 3.
    a.cmpi(0, 0);
    a.bcc(Cond::Eq, 5);
    a.cmpi(0, 1);
    a.bcc(Cond::Eq, 2);
    a.halt();
    a.halt();
    a.halt();
    assert_eq!(a.here(), 17);
    let mut kernel = k3[..408].to_vec();
    kernel.extend(a.to_bytes());
    kernel.extend_from_slice(&k3[408..]);
    fs::write(out.join("kernel.asm"), listing(&kernel, 0x4000)).unwrap();
    fs::write(out.join("kernel.bin"), kernel).unwrap();
}
