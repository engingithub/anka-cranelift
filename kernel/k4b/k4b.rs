use super::*;
use anka::anka64::{
    ankald::run_ankald,
    isa::{decode, disassemble, Cond, SP},
    os::{k4b_id, k4b_oracle, k4b_reply, k4p_live, k4p_retire},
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
fn k4b_reference() {
    let out = PathBuf::from(std::env::var_os("K4B_OUT").unwrap());
    let kernel = object("kernel", include!("kernel.inc"));
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(6, 0);
    a.pwrite(8, 6, 8);
    // Different CALL sites force each bank to carry its own return target.
    a.cmpi(8, 41);
    a.bcc(Cond::Ne, 3);
    a.call(0);
    a.bcc(Cond::Al, 2);
    a.call(0);
    a.pread(1, 6, 8);
    a.movi(0, 0);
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
    b.plocal(10, 0);
    b.pwrite(9, 10, 8);
    b.trap(0);
    b.pread(12, 10, 8);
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
        (0, 0, 80, 80)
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
    for (base, code) in [(0, &guest.bytes[..80]), (TEXT, sys.bytes.as_slice())] {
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
    for (q, mode) in (0..=16u64)
        .map(|q| (q, 0))
        .chain((1..=7).flat_map(|m| [0, 1].map(move |q| (q, m))))
    {
        let grant = match mode {
            4 => 3,
            7 => 99,
            _ => 2,
        };
        let observed = u64::from(mode == 3);
        let block = match mode {
            2 => 0,
            6 => 2,
            _ => 1,
        };
        let args = [[38, 4, grant, observed, block, 55], [38, 1, 3, 77, 0, 66]];
        let (blocked, reply) = k4b_oracle(
            &mut boot_linked(top, &guest).unwrap(),
            args[0],
            mode == 1,
            mode == 5,
        );
        let mut tickets: [Option<(u64, _)>; 3] = [None; 3];
        let mut replies = [None; 3];
        let mut serial = 0;
        let mut waited = false;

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
                c.r[..6].copy_from_slice(&args[slot as usize - 1]);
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
        put(&mut jobs[0], 46, if mode == 1 { 2 } else { 1 });
        put(&mut jobs[0], 47, u64::from(mode == 5));
        let mut slot = 0usize;
        let mut next = 0;
        let mut ticks = 0;
        let mut irqs = 0;
        let mut retired = [false; 3];
        let mut saved: [Option<(u64, [u64; 16], _, _, _)>; 3] = [None, None, None];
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
                    let (resume, mut words, bits, frames, returns) = saved[next].take().unwrap();
                    assert!(c.return_stack.is_empty() && c.frame_observation().is_none());
                    c.r.fill(99);
                    if let Some((_, id)) = tickets[next].take() {
                        assert_eq!(id, k4b_id(c));
                        let result = replies[next].take().unwrap();
                        k4b_reply(c, result);
                        words[..6].copy_from_slice(&result);
                    }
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
                        176 => {
                            if get(j, 22) != 0 {
                                waited = true;
                            }
                        }
                        336 => {
                            let i = get(j, 45) as usize;
                            assert_eq!(tickets[i].unwrap().0, get(j, 42));
                            let result = [get(j, 43), get(j, 44), 0, 0, 0, 0];
                            assert_eq!(result, if i == 1 { reply } else { [0, 1, 0, 0, 0, 0] });
                            assert!(replies[i].replace(result).is_none());
                        }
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
            assert_eq!(live, if depth < 2 { mask & !32 } else { mask });
            if pc == 76 {
                assert_eq!(live, 8);
            }
            let target = c.return_stack.last().map_or(0, |r| r.target);
            path.push(format!("{slot}:{pc}:{live}:{depth}:{target}"));
            if pc == 68 {
                assert_eq!(c.r[..6], if slot == 1 { reply } else { [0, 1, 0, 0, 0, 0] });
            }
            let trap = pc == 64 || pc == 40;
            if pc == 40 {
                assert_eq!(
                    (c.r[0], c.r[1], c.r[12]),
                    (0, 40 + slot as u64, 80 + slot as u64)
                );
                assert!(depth == 1 && target == 0 && c.r[SP as usize] == top - 64);
            }
            if pc == 64 {
                saved[slot] = Some((
                    68,
                    c.r,
                    flags(c),
                    c.frame_observation(),
                    c.return_stack.clone(),
                ));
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
            let regs = c.r;
            let ticket = if pc == 64 {
                serial += 1;
                tickets[slot] = Some((serial, k4b_id(c)));
                serial
            } else {
                0
            };
            let k = &mut jobs[0];
            put(k, 0, slot as u64);
            put(k, 1, (!trap) as u64);
            put(k, 41, ticket);
            for (r, v) in regs.into_iter().take(6).enumerate() {
                put(k, (35 + r) as u64, v);
            }
            slot = 0;
            ticks = 0;
            k.processes[0].core.pc = TEXT;
        }
        println!("q={q} interrupts={irqs} fetches={}", path.len());
        assert_eq!(waited, blocked);
        traces += &format!(
            "{q} {mode} {grant} {observed} {block} {irqs} {blocked} {status} {value} {}\n",
            path.join(","),
            status = reply[0],
            value = reply[1]
        );
    }
    fs::write(out.join("reference.tsv"), traces).unwrap();
}
