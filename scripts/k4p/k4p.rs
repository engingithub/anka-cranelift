use super::*;
use anka::anka64::{
    ankald::run_ankald,
    isa::{decode, disassemble, Cond, SP},
    os::{k4p_live, k4p_retire},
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

fn flags(c: &Anka64Core) -> [bool; 4] {
    [c.flags.z, c.flags.n, c.flags.c, c.flags.v]
}

#[test]
fn k4p_reference() {
    let out = PathBuf::from(std::env::var_os("K4P_OUT").unwrap());
    let kernel = object("kernel", include!("kernel.inc"));
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(2, 0);
    a.pwrite(8, 2, 8);
    // Different CALL sites force each bank to carry its own return target.
    a.cmpi(8, 41);
    a.bcc(Cond::Ne, 3);
    a.call(0);
    a.bcc(Cond::Al, 2);
    a.call(0);
    a.pread(1, 2, 8);
    a.trap(0);
    a.punframe();
    a.ret();
    let main = module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[("invoke", 20), ("invoke", 28)],
    )
    .unwrap();
    let mut b = Asm64::new();
    b.pframe(0);
    b.plocal(4, 0);
    b.pwrite(9, 4, 8);
    b.pread(10, 2, 8);
    b.pread(6, 4, 8);
    b.punframe();
    b.ret();
    let invoke = module(&b.to_bytes(), &Frame::fixture(), "invoke", &[]).unwrap();
    for blob in [&kernel, &main, &invoke] {
        AomModule::parse(blob).unwrap();
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    let guest = ankald_bridge::link_pair(&linker, &main, &invoke).unwrap();
    let sys = run_ankald(&linker, &[&kernel], "kernel").unwrap();
    assert_eq!(
        (sys.entry, guest.entry, guest.code_size, guest.lit_start),
        (0, 0, 76, 80)
    );
    for (name, bytes) in [
        ("kernel.aom", &kernel),
        ("main.aom", &main),
        ("invoke.aom", &invoke),
        ("kernel.bin", &sys.bytes),
        ("user.bin", &guest.bytes),
    ] {
        fs::write(out.join(name), bytes).unwrap();
    }
    let mut asm = String::new();
    for (base, code) in [(0, &guest.bytes[..76]), (TEXT, sys.bytes.as_slice())] {
        for (i, w) in code.chunks_exact(4).enumerate() {
            let ins = decode(u32::from_le_bytes(w.try_into().unwrap()));
            assert!(!ins.is_illegal());
            asm += &format!(
                "{:04x} {:08x} {}\n",
                base + i as u64 * 4,
                ins.raw,
                disassemble(&ins)
            );
        }
    }
    fs::write(out.join("user.asm"), asm).unwrap();
    fs::write(
        out.join("layout.txt"),
        format!(
            "{} {} {}\n",
            sys.bytes.len(),
            guest.code_size,
            guest.lit_start
        ),
    )
    .unwrap();
    let top = Frame::independent().stack_top() + Frame::fixture().size_bytes();
    let mut traces = String::new();
    for q in 0..=16u64 {
        let mut jobs = vec![];
        for slot in 0..3 {
            let mut job = boot_linked(top, &guest).unwrap();
            map(&mut job, TEXT, 0x180000, &sys.bytes, true);
            if slot == 0 {
                map(&mut job, PAGE, 0x181000, &[0; 4096], false);
                let c = &mut job.processes[0].core;
                let mut supervisor = Anka64Core::new(c.agent, c.domain);
                supervisor.address_map = c.address_map.clone();
                supervisor.privilege = Privilege::Supervisor;
                supervisor.pc = TEXT;
                *c = supervisor;
            } else {
                let c = &mut job.processes[0].core;
                c.trap_vector = TEXT;
                c.r[8] = 40 + slot;
                c.r[9] = 80 + slot;
            }
            jobs.push(job);
        }
        let put = |j: &mut Kernel, i: u64, v: u64| {
            j.fabric.write_physical(0x181000 + i * 8, &v.to_le_bytes());
        };
        let get = |j: &Kernel, i: u64| {
            u64::from_le_bytes(
                j.fabric
                    .read_physical(0x181000 + i * 8, 8)
                    .try_into()
                    .unwrap(),
            )
        };
        put(&mut jobs[0], 2, q);
        let mut slot = 0usize;
        let mut next = 0;
        let mut ticks = 0;
        let mut irqs = 0;
        let mut retired = [false; 3];
        let mut saved = [None, None, None];
        let mut path = vec![];
        loop {
            assert!(path.len() < 10000);
            let j = &mut jobs[slot];
            let c = &mut j.processes[0].core;
            let pc = c.pc;
            if slot == 0 {
                path.push(pc.to_string());
                let off = (pc - TEXT) as usize;
                let w = u32::from_le_bytes(sys.bytes[off..off + 4].try_into().unwrap());
                if w == 0xe8000000 {
                    let j = &mut jobs[next];
                    let c = &mut j.processes[0].core;
                    let (resume, words, bits, frames, returns) = saved[next].take().unwrap();
                    assert!(c.return_stack.is_empty() && c.frame_observation().is_none());
                    c.r.fill(99);
                    c.pc = pc;
                    assert!(matches!(c.step(&mut j.fabric), StepResult::Continue));
                    assert_eq!(
                        (c.pc, c.r, flags(c), c.frame_observation(), &c.return_stack),
                        (resume, words, bits, frames, &returns)
                    );
                    assert!(c.interrupts_enabled && c.event_frames.is_empty());
                    slot = next;
                    ticks = 0;
                    continue;
                }
                let step = c.step(&mut j.fabric);
                if matches!(step, StepResult::Halted) {
                    assert_eq!(retired, [false, true, true]);
                    assert_eq!((get(j, 3), get(j, 32)), (41, 42));
                    break;
                }
                assert!(matches!(step, StepResult::Continue), "{step:?}");
                if w >> 26 == 0x21 {
                    match w & 0x3ffff {
                        56 => {
                            next = get(j, 7) as usize;
                            assert!((1..=2).contains(&next) && !retired[next]);
                            if saved[next].is_none() {
                                slot = next;
                                ticks = 0;
                            }
                        }
                        120 => {
                            let id = get(j, 15) as usize;
                            assert!(!retired[id] && saved[id].is_none());
                            k4p_retire(&mut jobs[id]);
                            retired[id] = true;
                        }
                        _ => {}
                    }
                }
                continue;
            }
            let (mask, depth) = c.frame_observation().unwrap();
            // The reference can retain a stale local tag after PUNFRAME.
            // Report live authority only. The retired local is never readable.
            let live = k4p_live(c, &j.fabric);
            assert_eq!(live, if depth < 2 { mask & !4 } else { mask });
            if pc == 72 {
                assert_eq!(live, 2);
            }
            let target = c.return_stack.last().map_or(0, |r| r.target);
            path.push(format!("{slot}:{pc}:{live}:{depth}:{target}"));
            let trap = pc == 36;
            if trap {
                assert_eq!(
                    (c.r[0], c.r[1], c.r[6], c.r[10]),
                    (0, 40 + slot as u64, 80 + slot as u64, 40 + slot as u64)
                );
                assert!(depth == 1 && target == 0 && c.r[SP as usize] == top - 64);
            }
            let step = c.step(&mut j.fabric);
            assert!(matches!(step, StepResult::Continue), "{pc} {step:?}");
            ticks += 1;
            if !trap && (q == 0 || ticks < q) {
                continue;
            }
            if !trap {
                saved[slot] = Some((
                    c.pc,
                    c.r,
                    flags(c),
                    c.frame_observation(),
                    c.return_stack.clone(),
                ));
                c.post_timer_interrupt();
                assert!(c.deliver_pending());
                irqs += 1;
            }
            assert_eq!(c.pc, TEXT);
            assert!(
                c.return_stack.is_empty()
                    && c.frame_observation().is_none()
                    && !c.interrupts_enabled
            );
            let regs = [c.r[0], c.r[1], c.r[2]];
            let k = &mut jobs[0];
            put(k, 0, slot as u64);
            put(k, 1, (!trap) as u64);
            for (r, v) in regs.into_iter().enumerate() {
                put(k, (4 + slot * 4 + r) as u64, v);
            }
            slot = 0;
            ticks = 0;
            k.processes[0].core.pc = TEXT;
        }
        println!("q={q} interrupts={irqs} fetches={}", path.len());
        traces += &format!("{q} {irqs} {}\n", path.join(","));
    }
    fs::write(out.join("reference.tsv"), traces).unwrap();
}
