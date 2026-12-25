//! Replay the linked K2 return probes against standalone QEMU.
use mcpur2::boot::entry::Linked;
use std::{fs, path::PathBuf};
fn main() {
    let root = PathBuf::from(std::env::args_os().nth(1).unwrap());
    let mut runs = 0;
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
        let mut seen = std::collections::BTreeSet::new();
        for line in fs::read_to_string(&path).unwrap().lines() {
            let pc = m.cpu().pc;
            assert!(seen.insert(pc));
            if m.complete() {
                assert_eq!(line, format!("EXIT {pc} {} {result} 0", seen.len() - 1));
            } else {
                let step = m.step().unwrap();
                let (_, depth, _) = m.authority();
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
        assert_eq!(seen.len(), n / 4);
        assert_eq!(m.cpu().registers[0], result);
        assert_eq!(m.cpu().call_depth(), 0);
        assert!((0..12).all(|i| !m.cpu().tagged(i)));
        assert!(m.stack().iter().all(|&b| b == 0));
        runs += 1;
    }
    let expected = std::env::args().nth(2).map_or(23, |s| s.parse().unwrap());
    assert_eq!(runs, expected);
    println!("PASS MCPUR2 {runs} returns");
}
