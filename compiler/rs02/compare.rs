//! Replay the linked RS02 return probes against standalone QEMU.
use mcpur2::boot::entry::Linked;
use std::{fs, path::PathBuf};
fn main() {
    let root = PathBuf::from(std::env::args_os().nth(1).unwrap());
    reject_mutations(&root);
    let mut coverage = std::collections::BTreeMap::new();
    let mut runs: usize = 0;
    for row in fs::read_to_string(root.join("returns.tsv"))
        .unwrap()
        .lines()
    {
        let (file, args) = row.split_once(' ').unwrap();
        let [size, data, len, result]: [u64; 4] = args
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let path = root.join(file);
        let bytes = fs::read(path.with_file_name("user.bin")).unwrap();
        let n = size as usize;
        let mut m =
            Linked::load(&bytes[..n], &bytes[n.next_multiple_of(8)..], 0, [data, len]).unwrap();
        let mut original = None;
        let mut seen = std::collections::BTreeSet::new();
        for line in fs::read_to_string(&path).unwrap().lines() {
            let pc = m.cpu().pc;
            assert!(seen.insert(pc));
            if m.complete() {
                assert_eq!(line, format!("EXIT {pc} {} {result} 0", seen.len() - 1));
            } else {
                let step = m.step().unwrap();
                let (mask, depth, _) = m.authority();
                if file.starts_with("borrow/") || file.starts_with("cargo-") {
                    let reg = &m.cpu().registers;
                    match pc {
                        4 => {
                            assert!(m.cpu().tagged(6));
                            original = Some([reg[6], reg[7]]);
                        }
                        12 => assert_eq!(reg[..2], original.unwrap()),
                        20 => assert_eq!(
                            &m.stack()[4080..],
                            original.unwrap().map(u64::to_le_bytes).as_flattened()
                        ),
                        32 => assert_eq!(mask, 1), // only the shared argument
                        64 => {
                            assert_eq!(reg[0], data);
                            assert_eq!(mask, 0);
                        }
                        36 => {
                            assert_eq!(reg[0], 0);
                            assert_eq!(mask, 0);
                        }
                        44 => {
                            assert!(m.cpu().tagged(8));
                            assert_eq!(reg[8..10], original.unwrap());
                        }
                        48 => assert_eq!(reg[0], data),
                        _ => (),
                    }
                }
                assert_eq!(
                    line,
                    format!(
                        "STEP {pc} {:08x} {} {depth} {}",
                        step.word,
                        m.cpu().pc,
                        m.cpu().call_depth()
                    )
                );
            }
        }
        assert!(m.complete());
        let (_, visited) = coverage
            .entry(path.parent().unwrap().to_owned())
            .or_insert_with(|| (size, std::collections::BTreeSet::new()));
        visited.extend(seen);
        assert_eq!(m.cpu().registers[0], result);
        assert_eq!(m.cpu().call_depth(), 0);
        assert!((0..12).all(|i| !m.cpu().tagged(i)));
        assert!(m.stack().iter().all(|&b| b == 0));
        runs += 1;
    }
    for (size, visited) in coverage.into_values() {
        assert_eq!(visited, (0..size).step_by(4).collect());
    }
    let expected: usize = std::env::args().nth(2).unwrap().parse().unwrap();
    assert_eq!(runs, expected);
    println!("PASS MCPUR2 {runs} returns");
}

fn reject_mutations(root: &std::path::Path) {
    use mcpur2::boot::entry::Failure;
    let dir = root.join("borrow");
    let controls = fs::read_to_string(dir.join("faults.tsv")).unwrap();
    assert_eq!(controls.lines().count(), 7);
    for line in controls.lines() {
        let mut row = line.split_whitespace();
        let bytes = fs::read(dir.join(row.next().unwrap())).unwrap();
        let pc = row.next().unwrap().parse::<u64>().unwrap();
        let steps = row.next().unwrap().parse::<usize>().unwrap();
        let mut m = Linked::load(&bytes[..76], &bytes[80..], 0, [73, 0]).unwrap();
        for _ in 0..steps {
            m.step().unwrap();
        }
        assert_eq!(m.cpu().pc, pc);
        let regs = m.cpu().registers;
        let state = m.authority();
        let stack = m.stack().to_vec();
        assert!(matches!(m.step(), Err(Failure::Authority)));
        assert_eq!(m.cpu().pc, pc);
        assert_eq!(m.cpu().registers, regs);
        assert_eq!(m.authority(), state);
        assert_eq!(m.stack(), stack);
    }
    println!("PASS MCPUR2 7 borrow faults");
}
