use mcpur2::boot::entry::{
    rom::{Error, Rom},
    Failure, Phase,
};
const IMAGE: &[u8] = include_bytes!("../evidence/nested.rom");
const K: usize = 40;
const U: usize = K + 420;
fn patch(offset: usize, word: u32) -> Vec<u8> {
    let mut bytes = IMAGE.to_vec();
    bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    bytes
}

#[test]
fn compiled_frames_in_all_modes() {
    // A different supervisor argument must change the exported result
    // without changing the user code or any other saved register.
    for (sub, want) in [(2, 42), (3, 1)] {
        let (reset, mut m) = Rom::reset(&patch(K + 0x164, 0x44000000 | sub))
            .unwrap()
            .enter(70)
            .unwrap();
        assert_eq!(reset.len(), 70);
        assert!(reset.iter().all(|t| t.domain == 1));
        assert!(reset
            .iter()
            .any(|t| t.instruction.write == Some((15, 0x4000))));
        let mut peak = 0;
        for _ in 0..70 {
            assert_eq!(m.step().unwrap().domain, 2);
            peak = peak.max(m.active().unwrap().0.call_depth());
        }
        let user = m.active().unwrap().0.clone();
        assert_eq!((peak, user.call_depth(), user.pc), (2, 0, 348));
        assert_eq!(
            (user.registers[0], user.registers[13], user.registers[15]),
            (42, 0, 8192)
        );
        let stack = m.user_stack().unwrap().to_vec();
        assert_eq!(m.step().unwrap().after, Phase::Vector);
        for _ in 0..76 {
            let t = m.step().unwrap();
            assert_eq!(t.domain, 1);
            if t.after == Phase::User {
                break;
            }
        }
        let restored = m.active().unwrap().0;
        assert_eq!(restored.pc, 352);
        assert_eq!(restored.registers[0], want);
        assert_eq!(restored.registers[1..], user.registers[1..]);
        assert_eq!(restored.flags, user.flags);
        assert_eq!(m.user_stack().unwrap(), stack);
        assert_eq!(m.step().unwrap().after, Phase::Halted);
    }
}

#[test]
fn no_privilege_escape_or_unbalanced_return() {
    for (offset, word) in [(372, 0xe8000000), (372, 0xe4000007), (376, 0xc8000100)] {
        let result = Rom::reset(&patch(K + offset, word)).unwrap().enter(200);
        assert!(result.is_err());
    }
    // A nested CALL to launch commit cannot discard the outstanding return.
    assert!(matches!(
        Rom::reset(&patch(K + 412, 0xc8000001)).unwrap().enter(100),
        Err(Error::Device | Error::Instruction(_))
    ));
    for (offset, word) in [
        (U + 340, 0xe8000000),
        (U + 0x8c, 0xe8000000),
        (K + 0x8c, 0xe8000000),
    ] {
        let (_, mut m) = Rom::reset(&patch(offset, word)).unwrap().enter(70).unwrap();
        for _ in 0..160 {
            if m.step().is_err() {
                break;
            }
        }
        assert_eq!(m.phase(), Phase::Quarantine(Failure::Authority));
        assert_eq!(m.step(), Err(Failure::Authority));
    }
}

#[test]
fn shared_map_timer_stacks_keep_their_halves() {
    let mut bytes = include_bytes!("../evidence/timer.rom").to_vec();
    // First user ST would address the lower half assigned to slot 1.
    bytes[140..144].copy_from_slice(&0x84001000u32.to_le_bytes());
    let (_, mut m) = Rom::reset(&bytes).unwrap().enter(11).unwrap();
    assert_eq!(m.step(), Err(Failure::Stack));
    assert!(m.user_stack().unwrap().iter().all(|&v| v == 0));
}
