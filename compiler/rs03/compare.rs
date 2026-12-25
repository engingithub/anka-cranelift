//! Check every fetched user and supervisor instruction and every heap transaction.
use mcpur2::boot::entry::{Failure, Linked, Service};
use std::{fs, path::PathBuf};
fn main() {
    let out = PathBuf::from(std::env::args_os().nth(1).unwrap());
    let board = |name: &str, limit: &str, value: u64| {
        let image = fs::read(out.join(name)).unwrap();
        let rom = fs::read(out.join(format!("quota{limit}.bin"))).unwrap();
        let user = Linked::load(&image[..288], &image[288..], 0, [0, value]).unwrap();
        Service::new(user, &rom, 12, [0; 8], [0; 4], 0, 0).unwrap()
    };
    let runs = fs::read_to_string(out.join("runs.tsv")).unwrap();
    assert_eq!(runs.lines().count(), 12);
    for row in runs.lines() {
        let mut args = row.split_whitespace();
        let trace = fs::read_to_string(out.join(args.next().unwrap())).unwrap();
        let limit = args.next().unwrap();
        let input = args.next().unwrap().parse().unwrap();
        let result: u64 = args.next().unwrap().parse().unwrap();
        let mut b = board("user.bin", limit, input);
        let mut steps = 0;
        let mut next = 0x4000;
        let mut event = None;
        for line in trace.lines() {
            if line.starts_with("HEAP ") {
                assert!(event.replace(line).is_none());
                continue;
            }
            if line.starts_with("EXIT ") {
                assert_eq!(line, format!("EXIT {next} {steps} {result} 0"));
                break;
            }
            let before = b.user().heap_state();
            let step = b.step().unwrap();
            assert_eq!(step.pc, next);
            next = line.split_whitespace().nth(3).unwrap().parse().unwrap();
            assert_eq!(next, b.active_pc());
            let (mask, depth, _) = b.user().authority();
            let cpu = b.user().cpu();
            assert_eq!(
                line,
                format!(
                    "STEP {} {:08x} {next} {depth} {}",
                    step.pc,
                    step.word,
                    cpu.call_depth()
                )
            );
            let after = b.user().heap_state();
            if step.word == 0xe8000000 {
                let event = event.take().unwrap();
                let mut want = before;
                let fields: Vec<_> = event.split_whitespace().collect();
                match fields[1] {
                    "alloc" | "free" => {
                        let id: usize = fields[2].parse().unwrap();
                        let i: usize = fields[3].parse().unwrap();
                        if fields[1] == "alloc" {
                            assert_eq!(before[i], (0, 0, true));
                            assert!(cpu.tagged(0));
                            assert_eq!(cpu.registers[0] as u32, id as u32 + 1);
                            assert_eq!(&cpu.registers[1..4], &[0; 3]);
                            want[i] = (id, 8, true);
                        } else {
                            assert_eq!(before[i].0, id);
                            assert!(!cpu.tagged(0));
                            assert_eq!(&cpu.registers[..2], &[0, 0]);
                            want[i] = (0, 0, true);
                        }
                    }
                    "null" => {
                        assert_eq!(mask & 3, 0);
                        assert_eq!(&cpu.registers[..4], &[0, 0, 1, 0]);
                    }
                    _ => panic!("unexpected heap reply"),
                }
                assert_eq!(after, want);
            } else if step.pc == 96 {
                assert_eq!(after[0], (257, 8, input == 0));
            } else {
                assert_eq!(before, after);
            }
            if step.pc == 100 {
                assert_eq!(cpu.registers[6], input)
            }
            if step.pc == 224 {
                assert_eq!(cpu.registers[7], 0)
            }
            steps += 1;
        }
        assert_eq!(b.status(), 1);
        assert!(event.is_none());
        assert_eq!(b.user().cpu().registers[0], result);
        assert_eq!(b.user().heap_state(), [(0, 0, true); 2]);
        assert_eq!(b.user().authority(), (0, 0, 0));
        assert!(b.user().stack().iter().all(|&v| v == 0));
    }
    let faults = fs::read_to_string(out.join("faults.tsv")).unwrap();
    assert_eq!(faults.lines().count(), 6);
    for line in faults.lines() {
        let mut row = line.split_whitespace();
        let mut b = board(row.next().unwrap(), "1", 73);
        let pc: u64 = row.next().unwrap().parse().unwrap();
        let steps: usize = row.next().unwrap().parse().unwrap();

        for _ in 0..steps {
            b.step().unwrap();
        }
        assert_eq!(b.active_pc(), pc);
        let state = b.user().heap_state();
        let registers = b.user().cpu().registers;
        let auth = b.user().authority();
        assert!(matches!(b.step(), Err(Failure::Authority)), "{line}");
        assert_eq!(b.user().heap_state(), state);
        assert_eq!(b.user().cpu().registers, registers);
        assert_eq!(b.user().authority(), auth);
    }
    println!("PASS MCPUR2 12 heap runs and 6 fault controls");
}
