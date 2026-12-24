use super::*;
use anka::anka64::{
    ankald::run_ankald,
    isa::{decode, disassemble, Cond},
    state::{AgentId, Permissions, Privilege},
};
use std::{fs, path::PathBuf};
include!("scalar.inc");

fn call(a: &mut Asm64, op: i32, arg: i32) {
    a.movi(0, op);
    a.movi(1, arg);
    a.trap(0);
}
fn check(a: &mut Asm64, r: u8, v: i32) {
    a.cmpi(r, v);
    a.bcc(Cond::Eq, 2);
    a.halt();
}
fn parent() -> Asm64 {
    let mut a = Asm64::new();
    call(&mut a, 8, 0);
    check(&mut a, 0, -1);
    call(&mut a, 7, 2);
    check(&mut a, 0, 0);
    call(&mut a, 7, 2);
    check(&mut a, 0, -1);
    // Delay WAIT until the child has already exited, or attempt a
    // foreign read while its grant is live. Exercise both WAIT orders.
    a.cmpi(8, 4);
    a.bcc(Cond::Ne, 3);
    a.movi(7, 24576);
    a.ld(3, 7, 0);
    a.cmpi(8, 3);
    a.bcc(Cond::Ne, 31);
    for _ in 0..10 {
        call(&mut a, 2, 0);
    }
    call(&mut a, 8, 0);
    check(&mut a, 0, 0);
    check(&mut a, 1, 37);
    call(&mut a, 8, 0);
    check(&mut a, 0, -1);
    call(&mut a, 4, 0);
    check(&mut a, 0, 42);
    check(&mut a, 1, 1);
    call(&mut a, 4, 0);
    check(&mut a, 0, 0);
    check(&mut a, 1, 0);
    call(&mut a, 21, 8);
    check(&mut a, 0, 24576);
    a.ld(3, 0, 0);
    check(&mut a, 3, 0);
    a.movi(3, 77);
    a.st(3, 0, 0);
    call(&mut a, 0, 42);
    a.halt();
    a
}
fn child() -> Asm64 {
    let mut a = Asm64::new();
    call(&mut a, 21, 9);
    check(&mut a, 0, -1);
    call(&mut a, 21, 8);
    check(&mut a, 0, 24576);
    a.movi(7, 24576);
    a.movi(3, 42);
    a.st(3, 7, 0);
    call(&mut a, 2, 0);
    check(&mut a, 0, 0);
    a.ld(2, 7, 0);
    check(&mut a, 2, 42);
    call(&mut a, 3, 1);
    check(&mut a, 0, 0);
    call(&mut a, 3, 1);
    check(&mut a, 0, -1);
    call(&mut a, 22, 24575);
    check(&mut a, 0, -1);
    a.cmpi(8, 1);
    a.bcc(Cond::Eq, 16);
    call(&mut a, 22, 24576);
    check(&mut a, 0, 0);
    call(&mut a, 22, 24576);
    check(&mut a, 0, -1);
    a.cmpi(8, 2);
    a.bcc(Cond::Ne, 2);
    a.ld(2, 7, 0);
    call(&mut a, 0, 37);
    a.halt();
    a
}

const BASE: u64 = 0x4000;
const PORT: u64 = 0x5000;
#[test]
fn k4_reference() {
    anka::anka64::os::k4_oracle();
    let out = PathBuf::from(std::env::var_os("K4_OUT").unwrap());
    let modules = [
        object("kernel", include!("kernel.inc")),
        object("parent", parent()),
        object("child", child()),
    ];
    let linker = ankald_bridge::bootstrap().unwrap();
    let mut entries = vec![];
    let mut image = vec![];
    for (name, blob) in ["kernel", "parent", "child"].into_iter().zip(&modules) {
        AomModule::parse(blob).unwrap();
        fs::write(out.join(format!("{name}.aom")), blob).unwrap();
        let link = run_ankald(&linker, &[&modules[0], &modules[1], &modules[2]], name).unwrap();
        if !image.is_empty() {
            assert_eq!(image, link.bytes);
        }
        image = link.bytes;
        entries.push(link.entry);
    }
    assert!(image.len() <= 4096 && entries[0] == 0);
    println!("entries {entries:?}, size {}", image.len());
    fs::write(out.join("system.bin"), &image).unwrap();
    fs::write(
        out.join("entries.txt"),
        format!("{} {}\n", entries[1], entries[2]),
    )
    .unwrap();
    let mut asm = String::new();
    for (i, b) in image.chunks_exact(4).enumerate() {
        let ins = decode(u32::from_le_bytes(b.try_into().unwrap()));
        assert!(!ins.is_illegal());
        asm += &format!(
            "{:04x} {:08x} {}\n",
            BASE + 4 * i as u64,
            ins.raw,
            disassemble(&ins)
        );
    }
    fs::write(out.join("system.asm"), asm).unwrap();
    let mut traces = String::new();
    for quantum in [0, 1, 2, 3, 5, 7] {
        for mode in 0..5 {
            let mut f = Fabric::new(0x400000);
            let rom = f.alloc_object("rom", image.len() as u64, ObjectKind::Memory);
            assert!(
                f.place_object(rom, BASE)
                    && f.initialize_object(rom, 0, &image)
                    && f.seal_object(rom)
            );
            let page = f.alloc_object("port", 4096, ObjectKind::Memory);
            assert!(f.place_object(page, PORT) && f.initialize_object(page, 0, &[0; 4096]));
            let mut cores = vec![];
            let mut ram = vec![];
            for i in 0..3 {
                let dom = f.create_domain();
                let mut c = Anka64Core::new(AgentId(0), dom);
                f.grant(dom, rom, 0, image.len() as u64, Permissions::RX)
                    .unwrap();
                c.address_map.add(BASE, image.len() as u64, rom);
                c.pc = BASE + entries[i];
                c.trap_vector = BASE;
                c.r[8] = mode;
                if i == 0 {
                    c.privilege = Privilege::Supervisor;
                    f.grant(dom, page, 0, 4096, Permissions::RW).unwrap();
                    c.address_map.add(PORT, 4096, page);
                }
                let obj = f.alloc_object("slot", 8, ObjectKind::Memory);
                assert!(
                    f.place_object(obj, 0x6000 + i as u64 * 16)
                        && f.initialize_object(obj, 0, &[0; 8])
                );
                c.address_map.add(0x6000, 8, obj);
                ram.push(obj);
                cores.push(c);
            }
            let put = |f: &mut Fabric, i: u64, v: u64| {
                f.write_physical(PORT + i * 8, &v.to_le_bytes());
            };
            let get = |f: &Fabric, i: u64| {
                u64::from_le_bytes(f.read_physical(PORT + i * 8, 8).try_into().unwrap())
            };
            put(&mut f, 2, quantum);
            let mut slot = 0usize;
            let mut ticks = 0;
            let mut path = vec![];
            let mut owner = 0usize;
            let mut next = 0usize;
            let mut irqs = 0;
            let mut retired = [false; 3];
            let mut blocked = false;
            loop {
                assert!(path.len() < 50000);
                let pc = cores[slot].pc;
                let off = (pc - BASE) as usize;
                assert!(
                    off >= entries[slot] as usize
                        && off
                            < entries.get(slot + 1).copied().unwrap_or(image.len() as u64) as usize
                );
                let w = u32::from_le_bytes(image[off..off + 4].try_into().unwrap());
                path.push(off.to_string());
                if w == 0xe8000000 {
                    assert_eq!(slot, 0);
                    let c = &mut cores[next];
                    assert_eq!(c.event_frames.len(), 1);
                    for r in 0..3 {
                        c.r[r] = get(&f, (4 + 4 * next + r) as u64);
                    }
                    c.pc = pc;
                    assert!(matches!(c.step(&mut f), StepResult::Continue));
                    slot = next;
                    ticks = 0;
                    continue;
                }
                let step = cores[slot].step(&mut f);
                if let StepResult::Fault(_) = step {
                    assert!(
                        ((mode == 2 && slot == 2 && owner == 0)
                            || (mode == 4 && slot == 1 && owner == 2))
                            && w >> 26 == 0x20,
                        "{pc:x} {step:?}"
                    );
                    break;
                }
                if matches!(step, StepResult::Halted) {
                    assert!(
                        slot == 0
                            && retired[1]
                            && retired[2]
                            && mode != 2
                            && get(&f, 3) == 42
                            && get(&f, 24) == 3
                            && get(&f, 16) == 2
                            && owner == 0,
                        "{quantum} {mode} {slot} {pc:x}"
                    );
                    break;
                }
                if slot == 0 {
                    blocked |= get(&f, 17) == 2;
                    let new = get(&f, 4) as usize;
                    if owner != new {
                        if owner != 0 {
                            assert_eq!(new, 0);
                            f.revoke(ram[owner]);
                            f.write_physical(0x6000 + owner as u64 * 16, &[0; 8]);
                        } else {
                            f.grant(cores[new].domain, ram[new], 0, 8, Permissions::RW)
                                .unwrap();
                        }
                        owner = new;
                    }
                    if w >> 26 == 0x21 && w & 0x3ffff == 120 {
                        let j = get(&f, 15) as usize;
                        assert!(!retired[j] && j != owner && cores[j].event_frames.len() == 1);
                        retired[j] = true;
                        cores[j] = Anka64Core::new(AgentId(0), cores[j].domain);
                    }
                    if w >> 26 == 0x21 && w & 0x3ffff == 56 {
                        next = get(&f, 7) as usize;
                        assert!((next == 1 || next == 2) && !retired[next]);
                        if cores[next].event_frames.is_empty() {
                            slot = next;
                            ticks = 0;
                        }
                    }
                    continue;
                }
                ticks += 1;
                let trap = w == 0xe4000000;
                if !trap && (get(&f, 6) == 0 || ticks < get(&f, 6)) {
                    continue;
                }
                let c = &mut cores[slot];
                if !trap {
                    c.post_timer_interrupt();
                    assert!(c.deliver_pending());
                    irqs += 1;
                }
                assert_eq!(c.pc, BASE);
                put(&mut f, 0, slot as u64);
                put(&mut f, 1, (!trap) as u64);
                for r in 0..3 {
                    put(&mut f, (4 + 4 * slot + r) as u64, c.r[r]);
                }
                slot = 0;
                cores[0].pc = BASE;
            }
            println!(
                "q={quantum} mode={mode} irq={irqs} blocked={blocked} steps={}",
                path.len()
            );
            traces += &format!(
                "{quantum} {mode} {irqs} {} {} {}\n",
                blocked as u8,
                get(&f, 3),
                path.join(",")
            );
        }
    }
    fs::write(out.join("reference.tsv"), traces).unwrap();
}
