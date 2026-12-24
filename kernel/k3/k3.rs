use super::*;
use anka::anka64::{
    ankald::run_ankald,
    isa::{decode, disassemble, Cond, SP},
    os::{k3_oracle, k3_reply, k3_window},
    state::{Permissions, Privilege},
};
use std::{fs, path::PathBuf};
include!("scalar.inc");

const TEXT: u64 = 0x4000;
const PAGE: u64 = 0x5000;
fn map(k: &mut Kernel, v: u64, phys: u64, bytes: &[u8], code: bool) {
    let f = &mut k.fabric;
    let c = &mut k.processes[0].core;
    let len = bytes.len() as u64;
    let o = f.alloc_object("k3", len, ObjectKind::Memory);
    assert!(f.place_object(o, phys) && f.initialize_object(o, 0, bytes));
    if code {
        assert!(f.seal_object(o));
    }
    f.grant(
        c.domain,
        o,
        0,
        len,
        if code {
            Permissions::RX
        } else {
            Permissions::RW
        },
    )
    .unwrap();
    c.address_map.add(v, len, o);
}

#[test]
fn k3_reference() {
    let out = PathBuf::from(std::env::var_os("K3_OUT").unwrap());
    let startup = object("startup", include!("startup.inc"));
    let vector = object("vector", include!("vector.inc"));
    let mut user = Asm64::new();
    user.pframe(0);
    user.plocal(2, 0);
    user.pwrite(8, 2, 8);
    user.call(0);
    user.pread(10, 2, 8);
    user.punframe();
    user.ret();
    let main = module(
        &user.to_bytes(),
        &Frame::independent(),
        "main",
        &[("invoke", 12)],
    )
    .unwrap();
    let mut leaf = Asm64::new();
    leaf.pframe(0);
    leaf.trap(0);
    leaf.punframe();
    leaf.ret();
    let invoke = module(&leaf.to_bytes(), &Frame::fixture(), "invoke", &[]).unwrap();
    for bytes in [&startup, &vector, &main, &invoke] {
        AomModule::parse(bytes).unwrap();
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    let app = ankald_bridge::link_pair(&linker, &main, &invoke).unwrap();
    let boot = run_ankald(&linker, &[&startup, &vector], "startup").unwrap();
    let svc = run_ankald(&linker, &[&startup, &vector], "vector").unwrap();
    assert_eq!(boot.bytes, svc.bytes);
    assert_eq!(
        (boot.entry, app.entry, app.code_size, app.lit_start),
        (0, 0, 44, 48)
    );
    assert_eq!(
        svc.entry,
        AomModule::parse(&startup).unwrap().code.len() as u64
    );
    assert!(boot.code_size <= 4096);
    println!(
        "PASS: startup {} vector {} kernel {} user {}",
        boot.entry,
        svc.entry,
        boot.code_size,
        app.bytes.len()
    );
    for (name, b) in [
        ("startup.aom", &startup),
        ("vector.aom", &vector),
        ("main.aom", &main),
        ("invoke.aom", &invoke),
        ("kernel.bin", &boot.bytes),
        ("init.bin", &app.bytes),
    ] {
        fs::write(out.join(name), b).unwrap();
    }
    let mut listing = String::new();
    for (base, bytes) in [
        (0, &app.bytes[..44]),
        (TEXT, &boot.bytes[..boot.code_size as usize]),
    ] {
        for (i, w) in bytes.chunks_exact(4).enumerate() {
            let ins = decode(u32::from_le_bytes(w.try_into().unwrap()));
            assert!(!ins.is_illegal());
            listing += &format!(
                "{:04x} {:08x} {}\n",
                base + 4 * i as u64,
                ins.raw,
                disassemble(&ins)
            );
        }
    }
    fs::write(out.join("guest.asm"), listing).unwrap();
    let mut traces = String::new();
    let mut seen = std::collections::BTreeSet::new();
    let top = Frame::independent().stack_top() + Frame::fixture().size_bytes();
    for row in include_str!("cases.txt").lines() {
        let mut cols = row.split_whitespace();
        let name = cols.next().unwrap();
        let values: Vec<u64> = cols.map(|v| v.parse().unwrap()).collect();
        let [mode, sys, len, res1, res5, used, revoke, payload, expect] = values[..] else {
            panic!()
        };
        let mut k = boot_linked(top, &app).unwrap();
        let mut page = [0u64; 512];
        page[..8].copy_from_slice(&[0, 1, 44, 0, 0, app.bytes.len() as u64, 48, 1]);
        match mode {
            1 => page[0] = 1,
            2 => page[1] = 0,
            3 => page[2] = 0,
            4 => page[3] = 44,
            5 => page[4] = 500,
            6 => page[5] = 40,
            7 => page[6] = 40,
            8 => page[6] = 500,
            9 => page[7] = 0,
            _ => {}
        }
        map(&mut k, TEXT, 0x180000, &boot.bytes, true);
        map(
            &mut k,
            PAGE,
            0x181000,
            &page
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
            false,
        );
        let c = &mut k.processes[0].core;
        c.trap_vector = TEXT + svc.entry;
        c.r[0] = sys;
        c.r[1] = res1;
        c.r[4] = len;
        c.r[5] = res5;
        c.r[8] = payload;
        let mut reset = Anka64Core::new(c.agent, c.domain);
        reset.address_map = c.address_map.clone();
        reset.pc = TEXT;
        reset.privilege = Privilege::Supervisor;
        let mut launching = true;
        let mut path = vec![];
        let mut stage = vec![];
        let mut status = 0;
        let mut result = 0;
        let mut original = None;
        let mut reads = 0;
        for _ in 0..800 {
            let cpu = if launching {
                &mut reset
            } else {
                &mut k.processes[0].core
            };
            let pc = cpu.pc;
            if pc == 24 {
                assert_eq!(cpu.r[10], payload);
                assert_eq!(cpu.r[SP as usize], top);
                assert_eq!(cpu.frame_observation().unwrap().1, 0);
                assert!(cpu.event_frames.is_empty());
                status = 1;
                result = cpu.r[0];
                break;
            }
            seen.insert(pc);
            path.push(pc.to_string());
            let word = if pc >= TEXT {
                &boot.bytes[(pc - TEXT) as usize..]
            } else {
                &app.bytes[pc as usize..]
            };
            let op = u32::from_le_bytes(word[..4].try_into().unwrap());
            if op == 0xe8000000 {
                k3_reply(cpu);
            }
            let step = cpu.step(&mut k.fabric);
            if op == 0xf8000000 {
                assert!(matches!(step, StepResult::Halted), "{name} {step:?}");
                status = if launching { 2 } else { 3 };
                break;
            }
            assert!(
                matches!(step, StepResult::Continue),
                "{name} {pc:x} {step:?}"
            );
            if launching && k.fabric.read_physical(0x181000 + 224, 8)[0] == 1 {
                launching = false;
            } else if pc == 32 {
                let port = k3_window(&k, used);
                assert_eq!(k.processes[0].core.pc, TEXT + svc.entry);
                k.fabric.write_physical(0x181000, &[0; 4096]);
                for (i, v) in port.iter().enumerate() {
                    k.fabric
                        .write_physical(0x181000 + i as u64 * 8, &v.to_le_bytes());
                }
                if sys == 1 && used == 0 && revoke == 0 && len <= 8 {
                    let mut oracle = boot_linked(top, &app).unwrap();
                    let c = &mut oracle.processes[0].core;
                    c.r[0] = sys;
                    c.r[1] = res1;
                    c.r[4] = len;
                    c.r[5] = res5;
                    c.r[8] = payload;
                    for _ in 0..6 {
                        assert!(matches!(c.step(&mut oracle.fabric), StepResult::Continue));
                    }
                    original = Some(k3_oracle(&mut oracle));
                }
            } else if !launching && op >> 26 == 0x20 && (88..152).contains(&(op & 0x3ffff)) {
                reads += 1;
                if reads == revoke {
                    k.fabric.write_physical(0x181000 + 256, &[0; 72]);
                }
            } else if op == 0xe8000000 {
                assert_eq!(cpu.pc, 36);
                let count = u64::from_le_bytes(
                    k.fabric
                        .read_physical(0x181000 + 216, 8)
                        .try_into()
                        .unwrap(),
                );
                assert!(count <= 8);
                for i in 0..count {
                    stage.push(k.fabric.read_physical(0x181000 + 152 + 8 * i, 8)[0]);
                }
            }
        }
        assert_eq!(
            status,
            if mode != 0 {
                2
            } else if sys != 1 {
                3
            } else {
                1
            },
            "{name}"
        );
        if status == 1 {
            assert_eq!(result, expect, "{name}");
        }
        let bytes = if status == 1 && expect <= 8 {
            payload.to_le_bytes()[..expect as usize].to_vec()
        } else {
            vec![]
        };
        assert_eq!(stage, bytes, "{name}");
        if let Some(pair) = original {
            assert_eq!(pair, (result, bytes), "{name}");
        }
        if revoke != 0 {
            assert_eq!(reads, revoke);
        }
        traces += &format!(
            "{name} {status} {result} {} {}\n",
            if stage.is_empty() {
                "-".to_string()
            } else {
                stage.iter().map(|b| format!("{b:02x}")).collect()
            },
            path.join(",")
        );
    }
    fs::write(out.join("reference.tsv"), traces).unwrap();
    println!("PASS: {} unique guest PCs", seen.len());
}
