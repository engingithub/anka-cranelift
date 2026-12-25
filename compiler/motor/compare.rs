//! Cross-check both protected contexts against every TCG fetch.
use mcpur2::boot::entry::{contexts::Contexts, Linked};
use std::{fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(std::env::args_os().nth(1).expect("artifact directory"));
    let kernel = fs::read("docs/evidence/k4p/kernel.bin").unwrap();
    let mut runs = 0;
    for line in fs::read_to_string(root.join("terminal.tsv"))
        .unwrap()
        .lines()
    {
        let (file, row) = line.split_once(' ').unwrap();
        let [size, a, b, q, irqs, first, second]: [u64; 7] = row
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let path = root.join(file);
        let user = fs::read(path.with_file_name("user.bin")).unwrap();
        let n = size as usize;
        let users = [(a, 81), (b, 82)].map(|(x, y)| {
            Linked::load(&user[..n], &user[n.next_multiple_of(8)..], 0, [x, y]).unwrap()
        });
        let mut board = Contexts::protected(&kernel, users, q).unwrap();
        let mut count = 0;
        for s in fs::read_to_string(path)
            .unwrap()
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
            assert_eq!(s, format!("{prefix} {:08x}", step.word));
            count += 1;
        }
        assert!(board.quiescent());
        assert_eq!(board.interrupts(), irqs);
        assert_eq!(
            (board.registers()[3], board.registers()[32]),
            (first, second)
        );
        println!("PASS MCPUR2 {file} {count} fetches");
        runs += 1;
    }
    let expected = std::env::args().nth(2).map_or(6, |s| s.parse().unwrap());
    assert_eq!(runs, expected);
}
