//! Independent execution of each standalone QEMU trace on the K3 service board.
use mcpur2::boot::entry::{Linked, Service};
use std::{fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(std::env::args_os().nth(1).unwrap());
    let image = fs::read(out.join("user.bin")).unwrap();
    let kernel = fs::read("docs/evidence/k3/kernel.bin").unwrap();
    let mut total = 0;
    for line in fs::read_to_string(out.join("cases.tsv")).unwrap().lines() {
        let (name, fields) = line.split_once('\t').unwrap();
        let values = fields
            .split_whitespace()
            .map(|n| n.parse::<u64>().unwrap())
            .collect::<Vec<_>>();
        let [payload, offset, n, used, revoke, result] = values[..] else {
            panic!("case {name}")
        };
        let user = Linked::load(&image[..76], &image[80..], 0, [payload, offset]).unwrap();
        let desc = [0, 1, 76, 0, 0, image.len() as u64, 80, 1];
        let mut board =
            Service::new(user, &kernel, 408, desc, [99, 55, n, 44], used, revoke).unwrap();
        let mut traps = 0;
        let mut returns = 0;
        let trace = fs::read_to_string(out.join(format!("{name}.txt"))).unwrap();
        let mut uart = String::new();
        for row in trace.lines() {
            if let Some(hex) = row.strip_prefix("UART ") {
                uart = hex.to_string();
                continue;
            }
            if !row.starts_with("STEP ") {
                continue;
            }
            let fields = row.split_whitespace().collect::<Vec<_>>();
            let pc = fields[1].parse::<u64>().unwrap();
            if pc == 64 {
                let cpu = board.user().cpu();
                assert!(cpu.tagged(2));
                assert_eq!(
                    (
                        cpu.registers[0],
                        cpu.registers[1],
                        cpu.registers[3],
                        cpu.registers[4],
                        cpu.registers[5]
                    ),
                    (1, 0, offset, n, 0)
                );
                traps += 1;
            }
            let step = board
                .step()
                .unwrap_or_else(|e| panic!("{name} {pc}: {e:?}"));
            assert_eq!(
                (step.pc, step.word),
                (pc, u32::from_str_radix(fields[2], 16).unwrap()),
                "{name}"
            );
            if step.word == 0xe8000000 {
                returns += 1;
                assert_eq!(board.user().cpu().pc, 68);
                assert!(board.user().cpu().tagged(2));
                assert_eq!(board.user().cpu().call_depth(), 1);
            } else if returns == 0 {
                assert!(board.output().is_empty());
            }
            total += 1;
        }
        assert_eq!((traps, returns), if n == 0 { (0, 0) } else { (1, 1) });
        assert_eq!(board.status(), 1);
        let cpu = board.user().cpu();
        assert_eq!(
            (cpu.registers[0], cpu.registers[10], cpu.call_depth()),
            (result, payload, 0)
        );
        assert!(board.user().stack().iter().all(|&b| b == 0));
        let hex = board
            .output()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(hex, uart, "{name}");
    }
    assert!(total > 0);
    println!("PASS MCPUR2 {total} matching instruction fetches, tag, output and retirement checks");
}
