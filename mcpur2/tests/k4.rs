use mcpur2::boot::entry::{contexts::Contexts, Failure};
const IMAGE: &[u8] = include_bytes!("../../docs/evidence/k4/system.bin");
fn entries() -> [u64; 2] {
    include_str!("../../docs/evidence/k4/entries.txt")
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}
#[test]
fn process_traces() {
    let mut count = 0;
    for row in include_str!("../../docs/evidence/k4/reference.tsv").lines() {
        let mut fields = row.split_whitespace();
        let [q, mode, irq, blocked, result] =
            std::array::from_fn(|_| fields.next().unwrap().parse::<u64>().unwrap());
        let mut m = Contexts::new(IMAGE, entries(), q, mode).unwrap();
        let mut wait = false;
        let mut fault = None;
        for offset in fields.next().unwrap().split(',') {
            let pc = offset.parse::<usize>().unwrap();
            assert_eq!(m.pc(), pc as u64, "{mode} q={q} at {pc:x}");
            assert!(fault.is_none());
            match m.step() {
                Ok(s) => assert_eq!(s.word.to_le_bytes(), IMAGE[pc..pc + 4]),
                Err(e) => fault = Some(e),
            }
            wait |= m.registers()[17] != 0;
        }
        assert!(m.halted());
        assert_eq!(fault, matches!(mode, 2 | 4).then_some(Failure::Authority));
        assert_eq!(
            (m.interrupts(), wait as u64, m.registers()[3]),
            (irq, blocked, result)
        );
        assert_eq!(m.registers()[4], if mode == 4 { 2 } else { 0 });
        if fault.is_none() {
            assert!(m.quiescent());
            assert_eq!(
                (m.registers()[16], m.registers()[24], m.registers()[33]),
                (2, 3, 0)
            );
        }
        count += 1;
    }
    assert_eq!(count, 30);
}
#[test]
fn cannot_resume_without_saved_bank() {
    let mut image = IMAGE.to_vec();
    image[..4].copy_from_slice(&0xe8000000u32.to_le_bytes());
    let mut m = Contexts::new(&image, entries(), 1, 0).unwrap();
    assert_eq!(m.step(), Err(Failure::Continuation));
    assert_eq!(m.registers()[4], 0);
    assert_eq!(m.step(), Err(Failure::Stopped));
    assert!(Contexts::new(IMAGE, [4, 4], 0, 0).is_err());
}

#[test]
fn cannot_cross_banks_or_leave_saved_state() {
    let [parent, child] = entries().map(|i| i as usize);
    let mut controls = vec![(
        parent,
        0xc3c00000u32 | ((child - parent) / 4) as u32,
        Failure::Destination,
    )];
    // A scratch store instead of retirement must leave an outstanding event.
    for i in (0..parent).step_by(4) {
        if IMAGE[i..i + 4] == 0x84300078u32.to_le_bytes() {
            controls.push((i, 0x84300180, Failure::Continuation));
        }
    }
    assert_eq!(controls.len(), 3);
    for (off, word, reason) in controls {
        let mut image = IMAGE.to_vec();
        image[off..off + 4].copy_from_slice(&word.to_le_bytes());
        let mut m = Contexts::new(&image, entries(), 1, 0).unwrap();
        let fault = (0..50000).find_map(|_| m.step().err());
        assert_eq!(fault, Some(reason));
    }
}
