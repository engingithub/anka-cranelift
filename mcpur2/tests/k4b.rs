use mcpur2::boot::entry::{contexts::Contexts, Linked};
const K: &[u8] = include_bytes!("../../docs/evidence/k4b/kernel.bin");
const U: &[u8] = include_bytes!("../../docs/evidence/k4b/user.bin");
#[test]
fn blocking_reply_across_switches() {
    let mut count = 0;
    for row in include_str!("../../docs/evidence/k4b/reference.tsv").lines() {
        let mut parts = row.split_whitespace();
        let period = parts.next().unwrap().parse().unwrap();
        let [mode, grant, observed, block] =
            std::array::from_fn(|_| parts.next().unwrap().parse::<u64>().unwrap());
        let interrupts = parts.next().unwrap().parse::<u64>().unwrap();
        let blocked = parts.next().unwrap() == "true";
        let mut waited = false;
        let [status, value] =
            std::array::from_fn(|_| parts.next().unwrap().parse::<u64>().unwrap());
        let users = [41, 42].map(|v| Linked::load(&U[..80], &U[80..], 0, [v, v + 40]).unwrap());
        let mut board = Contexts::blocking(
            K,
            users,
            period,
            [[38, 4, grant, observed, block, 55], [38, 1, 3, 77, 0, 66]],
            if mode == 1 { 2 } else { 1 },
            mode == 5,
        )
        .unwrap();
        for record in parts.next().unwrap().split(',') {
            let (bytes, pc) = if let Some((i, u)) = board.active_user() {
                let c = u.cpu();
                let (mask, depth, target) = u.authority();
                assert_eq!(record, format!("{i}:{}:{mask}:{depth}:{target}", c.pc));
                if c.pc == 68 {
                    assert_eq!(
                        c.registers[..6],
                        if i == 1 {
                            [status, value, 0, 0, 0, 0]
                        } else {
                            [0, 1, 0, 0, 0, 0]
                        }
                    );
                }
                if c.pc == 40 {
                    assert_eq!(
                        (c.registers[1], c.registers[12]),
                        (40 + i as u64, 80 + i as u64)
                    );
                }
                (U, c.pc as usize)
            } else {
                let pc = board.pc() as usize;
                assert_eq!(record, (pc + 0x4000).to_string());
                (K, pc)
            };
            let step = board
                .step()
                .unwrap_or_else(|e| panic!("q={period} record={record} {e:?}"));
            waited |= board.registers()[22] != 0;
            assert_eq!(step.word.to_le_bytes(), bytes[pc..pc + 4]);
        }
        assert!(board.quiescent());
        assert_eq!(waited, blocked);
        assert_eq!(board.registers()[52], 77);
        assert_eq!(board.interrupts(), interrupts);
        assert_eq!((board.registers()[3], board.registers()[32]), (41, 42));
        count += 1;
    }
    assert_eq!(count, 31);
}
