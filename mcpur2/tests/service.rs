use mcpur2::boot::entry::{Linked, Service};
const USER: &[u8] = include_bytes!("../../docs/evidence/k3/init.bin");
const KERNEL: &[u8] = include_bytes!("../../docs/evidence/k3/kernel.bin");

fn machine(kernel: &[u8], v: &[u64]) -> Service {
    let user = Linked::load(&USER[..44], &USER[48..], 0, [v[7], 0]).unwrap();
    let mut d = [0, 1, 44, 0, 0, USER.len() as u64, 48, 1];
    match v[0] {
        1 => d[0] = 1,
        2 => d[1] = 0,
        3 => d[2] = 0,
        4 => d[3] = 44,
        5 => d[4] = 500,
        6 => d[5] = 40,
        7 => d[6] = 40,
        8 => d[6] = 500,
        9 => d[7] = 0,
        _ => {}
    }
    Service::new(user, kernel, 408, d, [v[1], v[3], v[2], v[4]], v[5], v[6]).unwrap()
}

#[test]
fn service_matches_mcpur() {
    let mut cases = include_str!("../../docs/evidence/k3/cases.txt").lines();
    let mut count = 0;
    for line in include_str!("../../docs/evidence/k3/reference.tsv").lines() {
        let mut case = cases.next().unwrap().split_whitespace();
        let mut row = line.split_whitespace();
        let name = row.next().unwrap();
        assert_eq!(case.next(), Some(name));
        let v = case.map(|s| s.parse::<u64>().unwrap()).collect::<Vec<_>>();
        let mut m = machine(KERNEL, &v);
        let status = row.next().unwrap().parse::<u8>().unwrap();
        let result = row.next().unwrap().parse::<u64>().unwrap();
        let output = row.next().unwrap();
        for pc in row
            .next()
            .unwrap()
            .split(',')
            .map(|n| n.parse::<usize>().unwrap())
        {
            let step = m
                .step()
                .unwrap_or_else(|e| panic!("{name} expected {pc:x} {e:?}"));
            assert_eq!(step.pc, pc as u64, "{name}");
            let (image, i) = if pc >= 0x4000 {
                (KERNEL, pc - 0x4000)
            } else {
                (USER, pc)
            };
            assert_eq!(step.word.to_le_bytes(), image[i..i + 4]);
            if step.word == 0xe8000000 {
                assert_eq!(m.user().cpu().pc, 36);
                assert!(m.user().cpu().tagged(2));
                assert_eq!(m.user().cpu().call_depth(), 1);
            } else if pc >= 0x4000 {
                assert!(m.output().is_empty());
            }
        }
        assert_eq!(m.status(), status);
        if status == 1 {
            assert_eq!(m.user().cpu().registers[0], result);
            assert_eq!(m.user().cpu().registers[10], v[7]);
            assert_eq!(m.user().cpu().call_depth(), 0);
            assert!(m.user().stack().iter().all(|&b| b == 0));
        }
        let bytes = m
            .output()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(bytes, if output == "-" { "" } else { output });
        count += 1;
    }
    assert!(cases.next().is_none());
    assert_eq!(count, 35);
}

#[test]
fn missing_handler_and_missing_return_never_publish() {
    for addr in [408, 1600] {
        let mut image = KERNEL.to_vec();
        image[addr..addr + 4].fill(0);
        let mut m = machine(&image, &[0, 1, 8, 0, 0, 0, 0, 42]);
        let mut failed = false;
        for _ in 0..800 {
            if m.step().is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed && m.output().is_empty());
    }
}
