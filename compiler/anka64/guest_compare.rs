//! Replay the exact same images, checking register values at both trap sites.
use mcpur2::boot::entry::{Linked, Service};
use std::{fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(std::env::args_os().nth(1).unwrap());
    let image = fs::read(out.join("user.bin")).unwrap();
    let kernel = fs::read(out.join("kernel.bin")).unwrap();
    for (name, used, revoke, status) in [
        ("success", 0, 0, 0),
        ("quota", 65529, 0, 1),
        ("revoked", 0, 4, 1),
    ] {
        let user = Linked::load(&image[..152], &image[152..], 0, [0, 0]).unwrap();
        let desc = [0, 1, 152, 0, 0, image.len() as u64, 152, 1];
        let mut board =
            Service::new(user, &kernel, 408, desc, [99, 55, 63, 44], used, revoke).unwrap();
        let mut traps = vec![];
        let mut fetches = 0;
        let mut reads = 0;
        let expected: &[u8] = if status == 0 { b"Anka64!\n" } else { b"" };
        let trace = fs::read_to_string(out.join(format!("{name}.txt"))).unwrap();
        for row in trace.lines().filter(|s| s.starts_with("STEP ")) {
            let fields = row.split_whitespace().collect::<Vec<_>>();
            let pc = fields[1].parse::<u64>().unwrap();
            let word = u32::from_str_radix(fields[2], 16).unwrap();
            let cpu = board.user().cpu();
            if word == 0xe4000000 {
                assert!(!cpu.tagged(0));
                traps.push(cpu.registers[0]);
                if pc == 140 {
                    assert!(cpu.tagged(2));
                    assert_eq!(
                        (
                            cpu.registers[1],
                            cpu.registers[3],
                            cpu.registers[4],
                            cpu.registers[5]
                        ),
                        (0, 0, 8, 0)
                    );
                } else {
                    assert_eq!((pc, cpu.registers[1], cpu.call_depth()), (96, status, 0));
                    assert_eq!(board.output(), expected);
                }
            }
            if pc == 72 {
                assert_eq!(cpu.registers[0], if status == 0 { 8 } else { u64::MAX });
            }
            let step = board.step().unwrap();
            assert_eq!((step.pc, step.word), (pc, word));
            if pc == 0x41bc {
                assert_eq!(step.write, Some((0, status)));
                reads += 1;
            }
            fetches += 1;
        }
        assert_eq!(traps, [1, 0]);
        assert_eq!((reads, board.status()), (1, 3));
        assert_eq!(board.output(), expected);
        println!("PASS MCPUR2 single guest {name} status {status} {fetches} fetches");
    }
}
