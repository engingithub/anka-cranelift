use mcpur2::boot::entry::{contexts::Contexts, Linked};
const K: &[u8] = include_bytes!("../../docs/evidence/k4p/kernel.bin");
const U: &[u8] = include_bytes!("../../docs/evidence/k4p/user.bin");
#[test]
fn protected_timer_switches() {
    let mut count = 0;
    for row in include_str!("../../docs/evidence/k4p/reference.tsv").lines() {
        let mut parts = row.split_whitespace();
        let period = parts.next().unwrap().parse().unwrap();
        let interrupts = parts.next().unwrap().parse::<u64>().unwrap();
        let users = [41, 42].map(|v| Linked::load(&U[..76], &U[80..], 0, [v, v + 40]).unwrap());
        let mut board = Contexts::protected(K, users, period).unwrap();
        for record in parts.next().unwrap().split(',') {
            let (bytes, pc) = if let Some((i, u)) = board.active_user() {
                let c = u.cpu();
                let (mask, depth, target) = u.authority();
                assert_eq!(record, format!("{i}:{}:{mask}:{depth}:{target}", c.pc));
                if c.pc == 36 {
                    assert_eq!(
                        (c.registers[1], c.registers[6], c.registers[10]),
                        (40 + i as u64, 80 + i as u64, 40 + i as u64)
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
            assert_eq!(step.word.to_le_bytes(), bytes[pc..pc + 4]);
        }
        assert!(board.quiescent());
        assert_eq!(board.interrupts(), interrupts);
        assert_eq!((board.registers()[3], board.registers()[32]), (41, 42));
        count += 1;
    }
    assert_eq!(count, 17);
}
