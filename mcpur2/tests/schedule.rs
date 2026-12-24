//! Execute the exact guest bytes and compare every PC with MCPUR.
use mcpur2::boot::entry::Linked;
use std::collections::BTreeSet;

const MODULE: &[u8] = include_bytes!("../../docs/evidence/k2/is_schedulable.aom");
const FIRST: &[u8] = include_bytes!("../../docs/evidence/k2/predicate-first.bin");
const SECOND: &[u8] = include_bytes!("../../docs/evidence/k2/process-first.bin");
const CASES: &str = include_str!("../../docs/evidence/k2/schedule.tsv");

#[test]
fn scheduler_matches_rust_and_mcpur() {
    assert_eq!(&MODULE[112..292], &FIRST[..180]);
    assert_eq!(&SECOND[24..28], &0xb0000001u32.to_le_bytes());
    assert_eq!(&SECOND[28..204], &MODULE[116..292]);
    let mut rows = CASES.lines();
    for (name, image, entry, leaf) in [
        ("predicate-first", FIRST, 180, 0),
        ("process-first", SECOND, 0, 24),
    ] {
        let mut seen = BTreeSet::new();
        for n in 0..512u64 {
            let mut parts = rows.next().unwrap().split_whitespace();
            assert_eq!(parts.next(), Some(name));
            let word = parts.next().unwrap().parse::<u64>().unwrap();
            let expected = parts.next().unwrap().parse::<u64>().unwrap();
            let bytes = word.to_le_bytes();
            assert_eq!(bytes[0] as u64, n & 3);
            for (i, &b) in bytes.iter().enumerate().skip(1) {
                assert_eq!(b as u64, n >> (i + 1) & 1);
            }
            assert_eq!(expected, u64::from(n == 0));
            let mut m = Linked::load(&image[..204], &image[208..], entry, [word, 0]).unwrap();
            for reference in parts.next().unwrap().split(',') {
                let pc = reference.parse::<usize>().unwrap();
                let s = m.step().unwrap();
                assert_eq!(s.pc, pc as u64);
                assert_eq!(s.word.to_le_bytes(), image[pc..pc + 4]);
                if (leaf..leaf + 180).contains(&pc) {
                    seen.insert(pc);
                }
            }
            assert!(m.complete());
            assert_eq!(m.cpu().pc, entry + 20);
            assert_eq!(m.cpu().registers[0], expected);
            assert_eq!(m.cpu().registers[15], 0x2000);
            assert_eq!(m.cpu().registers[13], 0);
            assert_eq!(m.cpu().call_depth(), 0);
            assert!(m.stack().iter().all(|&b| b == 0));
            assert!((0..12).all(|r| !m.cpu().tagged(r)));
        }
        assert_eq!(seen.len(), 45);
        println!("{name} matched all 512 reference traces and 45 predicate instructions");
    }
    assert_eq!(rows.next(), None);
}
