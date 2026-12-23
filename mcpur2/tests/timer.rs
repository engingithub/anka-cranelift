use mcpur2::boot::entry::{
    rom::{Error, Rom},
    Cause, Phase,
};

const ROM: &[u8] = include_bytes!("../evidence/timer.rom");

#[test]
fn guest_switches_out_and_back() {
    let (reset, mut m) = Rom::reset(ROM).unwrap().enter(11).unwrap();
    assert_eq!(reset.len(), 11);
    let id = m.context_id();
    assert_eq!(m.step().unwrap().instruction.write, Some((0, 40)));
    let original = m.active().unwrap().0.clone();
    for (slot, steps, pc) in [(0, 13, 8), (1, 11, 20)] {
        let from = m.context_id();
        assert_eq!(m.context_slot(), slot);
        assert!(m.timer_pending());
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
        let h = m.saved().unwrap().0;
        assert_eq!((h.context, h.return_pc), (from, pc));
        for _ in 0..steps {
            assert_eq!(m.deliver_pending(), Ok(None));
            assert_eq!(m.context_id(), from);
            m.step().unwrap();
        }
        assert_eq!(m.phase(), Phase::User);
        assert_ne!(m.context_id(), from);
        assert!(!m.timer_pending());
        if slot == 0 {
            let other = m.active().unwrap().0;
            assert_eq!((other.pc, other.registers[15]), (16, 0x1800));
            assert_eq!(m.step().unwrap().instruction.write, Some((0, 99)));
        }
    }
    assert_eq!(m.context_id(), id);
    assert_eq!(m.active(), Some((&original, true)));
    assert_eq!(m.step().unwrap().instruction.write, Some((0, 42)));
    assert_eq!(m.step().unwrap().after, Phase::Halted);
}

#[test]
fn pending_device_survives_a_context_exchange() {
    let (_, mut m) = Rom::reset(ROM).unwrap().enter(11).unwrap();
    m.step().unwrap();
    m.post_device();
    assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
    for _ in 0..13 {
        m.step().unwrap();
    }
    assert_eq!(m.context_slot(), 1);
    assert!(m.device_pending());
    assert_eq!(m.deliver_pending(), Ok(Some(Cause::Device)));
    // Timer expires during the masked device handler.
    for _ in 0..6 {
        m.step().unwrap();
    }
    assert_eq!(m.context_slot(), 1);
    assert_eq!(m.phase(), Phase::User);
    assert_eq!(m.active().unwrap().0.pc, 16);
    assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
}

#[test]
fn bad_peer_and_timer_settings_fail_boot() {
    // Reset begins at 52. Secondary entry, then initial countdown.
    for (pc, word, error) in [
        (72, 0x58800002u32, Error::Entry),
        (72, 0x58800018, Error::Entry),
        (80, 0x58800000, Error::Device),
        (56, 0x58801800, Error::Stack),
    ] {
        let mut bytes = ROM.to_vec();
        bytes[40 + pc..44 + pc].copy_from_slice(&word.to_le_bytes());
        assert_eq!(Rom::reset(&bytes).unwrap().enter(11).err(), Some(error));
    }
}
