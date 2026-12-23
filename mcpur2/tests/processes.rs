use mcpur2::boot::entry::{
    rom::{Error, Rom},
    Cause, Failure, Phase,
};
const ROM: &[u8] = include_bytes!("../evidence/processes.rom");
const K: usize = 48;
const A: usize = K + 96;
const B: usize = A + 24;
fn patch(offset: usize, word: u32) -> Vec<u8> {
    let mut rom = ROM.to_vec();
    rom[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    rom
}

#[test]
fn same_virtual_addresses_distinct_backing() {
    let (_, mut m) = Rom::reset(ROM).unwrap().enter(11).unwrap();
    let a = m.context_id();
    for (slot, base, stack, value, count) in
        [(0, 0x5000, 0x7ff8, 40, 13), (1, 0xa000, 0xcff8, 99, 11)]
    {
        assert_eq!(m.context_slot(), slot);
        let id = m.context_id();
        let domain = 2 + slot as u64;
        assert_eq!(m.user_domain(), domain);
        let cpu = m.active().unwrap().0;
        assert_eq!((cpu.pc, cpu.registers[15]), (4, 0x2000));
        assert!(m.user_stack().unwrap().iter().all(|b| *b == 0));
        assert_eq!(m.step().unwrap().instruction.address, base + 4);
        assert_eq!(m.step().unwrap().store, Some((stack, value)));
        if slot == 1 {
            assert_eq!(m.step().unwrap().instruction.write, Some((0, 99)));
        }
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
        let h = m.saved().unwrap().0;
        assert_eq!((h.context, h.user_domain, h.user_map), (id, domain, domain));
        for _ in 0..count {
            assert_eq!(m.context_id(), id);
            m.step().unwrap();
        }
        assert_ne!(m.context_id(), id);
        assert_eq!(m.phase(), Phase::User);
        assert!(m.saved().is_none());
    }
    assert_eq!(m.context_id(), a);
    let load = m.step().unwrap().instruction;
    assert_eq!((load.address, load.write), (0x500c, Some((0, 40))));
    assert_eq!(m.step().unwrap().instruction.write, Some((0, 42)));
    assert_eq!(m.step().unwrap().after, Phase::Halted);
}

#[test]
fn invalid_user_access_cannot_select_another_bank() {
    for addr in [0, 0xff8, 0x1fff, 0x2000, 0x3ff8, 0x7ff8, 0x9030, 0xcff8] {
        for op in [0x80000000, 0x84000000] {
            // R1 is zero. Use the immediate as a candidate virtual address.
            let rom = patch(A + 8, op | 0x40000 | addr);
            let (_, mut m) = Rom::reset(&rom).unwrap().enter(11).unwrap();
            m.step().unwrap();
            assert_eq!(m.step(), Err(Failure::Stack));
            assert!(m.user_stack().unwrap().iter().all(|b| *b == 0));
            assert!(m.kernel_stack().iter().all(|b| *b == 0));
            assert!(m.active().is_none());
        }
    }
}

#[test]
fn peer_geometry_and_entry_are_checked_independently() {
    for n in 0..ROM.len() {
        assert!(Rom::reset(&ROM[..n]).is_err());
    }
    for n in [0, 3, 16, 24, u32::MAX] {
        assert!(Rom::reset(&patch(40, n)).is_err());
    }
    // PC 20 exists in A's 24-byte code, outside B's 20-byte code.
    assert_eq!(
        Rom::reset(&patch(K + 72, 0x58800014))
            .unwrap()
            .enter(11)
            .err(),
        Some(Error::Entry)
    );
    // Omit the secondary PC store.
    assert_eq!(
        Rom::reset(&patch(K + 76, 0x58800004))
            .unwrap()
            .enter(11)
            .err(),
        Some(Error::Device)
    );
    assert_eq!(ROM.len(), B + 20);
}
