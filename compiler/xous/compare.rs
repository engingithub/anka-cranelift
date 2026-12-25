use mcpur2::boot::entry::{contexts::Contexts, Linked};
// Replay every QEMU fetch against the independent MCPUR2 protected board.
fn main() {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).expect("artifact directory"));
    let k = std::fs::read("docs/evidence/k4p/kernel.bin").unwrap();
    for (name, status) in [("original", 101), ("changed", 73)] {
        let dir = root.join(name);
        let u = std::fs::read(dir.join("user.bin")).unwrap();
        for q in [0, 1] {
            let users = [41, 42].map(|v| Linked::load(&u[..44], &u[48..], 0, [v, v + 40]).unwrap());
            let mut board = Contexts::protected(&k, users, q).unwrap();
            let trace = std::fs::read_to_string(dir.join(format!("qemu-q{q}.txt"))).unwrap();
            let mut count = 0;
            for line in trace
                .lines()
                .filter(|s| s.starts_with("USER ") || s.starts_with("K4 "))
            {
                let prefix = if let Some((i, job)) = board.active_user() {
                    let (mask, depth, target) = job.authority();
                    format!("USER {i}:{}:{mask}:{depth}:{target}", job.cpu().pc)
                } else {
                    format!("K4 {}", board.pc())
                };
                let step = board.step().unwrap();
                assert_eq!(line, format!("{prefix} {:08x}", step.word));
                count += 1;
            }
            assert!(board.quiescent());
            assert_eq!(board.interrupts(), q * 10);
            assert_eq!(
                (board.registers()[3], board.registers()[32]),
                (status, status)
            );
            println!("PASS MCPUR2 {name} q={q} {count} fetches");
        }
    }
}
