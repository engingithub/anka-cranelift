use mcpur2::boot::entry::{
    rom::{Error, Rom},
    Cause, Failure, Phase,
};
const ROM: &[u8] = include_bytes!("../evidence/console.rom");
const RESET: usize = 40 + 152;
const BOOT: &[u8] = b"Anka64 dev v1\n";
fn patch(offset: usize, word: u32) -> Vec<u8> {
    let mut image = ROM.to_vec();
    image[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    image
}

#[test]
fn guest_bytes_and_timer_return() {
    let mut bytes = vec![];
    let (trace, mut m) = Rom::reset(ROM)
        .unwrap()
        .enter_with_sink(80, |v| {
            bytes.push(v);
            true
        })
        .unwrap();
    assert_eq!(bytes, BOOT);
    assert_eq!(trace.len(), 80);
    assert!(trace.iter().all(|t| t.domain == 1));
    assert_eq!(m.step().unwrap().domain, 2);
    assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
    for _ in 0..37 {
        let t = m.step().unwrap();
        assert_eq!(t.domain, 1);
        m.drain_tx(|b| {
            bytes.push(b);
            true
        });
    }
    assert_eq!(bytes, b"Anka64 dev v1\ntimer\n");
    assert_eq!(m.active().unwrap().0.registers[0], 42);
    assert_eq!(m.step().unwrap().after, Phase::Halted);
    let mut changed = vec![];
    Rom::reset(&patch(RESET + 16, 0x58000042))
        .unwrap()
        .enter_with_sink(80, |v| {
            changed.push(v);
            true
        })
        .unwrap();
    assert_eq!(changed, b"Bnka64 dev v1\n");
}

#[test]
fn backpressure_is_bounded_and_fifo() {
    let mut offered = Vec::new();
    assert!(matches!(
        Rom::reset(ROM).unwrap().enter_with_sink(200, |b| {
            offered.push(b);
            false
        }),
        Err(Error::Budget)
    ));
    assert!(!offered.is_empty() && offered.iter().all(|&b| b == b'A'));
    let mut bytes = vec![];
    let mut stalled = 40;
    let (trace, _) = Rom::reset(ROM)
        .unwrap()
        .enter_with_sink(200, |b| {
            if stalled > 0 {
                stalled -= 1;
                false
            } else {
                bytes.push(b);
                true
            }
        })
        .unwrap();
    assert!(trace.len() > 80);
    assert_eq!(bytes, BOOT);
}

#[test]
fn pending_bytes_survive_launch_and_eret_but_not_cold_reset() {
    let mut bytes = vec![];
    let (_, mut m) = Rom::reset(ROM)
        .unwrap()
        .enter_with_sink(80, |b| {
            if bytes.len() == 10 {
                false
            } else {
                bytes.push(b);
                true
            }
        })
        .unwrap();
    for _ in 0..4 {
        m.drain_tx(|b| {
            bytes.push(b);
            true
        });
    }
    assert_eq!(bytes, BOOT);
    m.step().unwrap();
    m.deliver_pending().unwrap();
    for _ in 0..37 {
        m.step().unwrap();
        m.drain_tx(|b| {
            if bytes.len() < BOOT.len() + 2 {
                bytes.push(b);
                true
            } else {
                false
            }
        });
    }
    assert_eq!(m.phase(), Phase::User);
    m.drain_tx(|b| {
        assert_eq!(b, b'm');
        true
    });
    drop(m);
    let mut fresh = vec![];
    Rom::reset(ROM)
        .unwrap()
        .enter_with_sink(80, |b| {
            fresh.push(b);
            true
        })
        .unwrap();
    assert_eq!(fresh, BOOT);
}

#[test]
fn invalid_mmio_does_not_emit() {
    // LD TX, ST READY, misalignment, oversized value, unsupported width.
    for (pc, word) in [
        (4, 0x80840008),
        (20, 0x84040000),
        (20, 0x84040009),
        (16, 0x58000100),
        (20, 0x88040008),
    ] {
        let mut bytes = vec![];
        assert!(matches!(
            Rom::reset(&patch(RESET + pc, word))
                .unwrap()
                .enter_with_sink(80, |b| {
                    bytes.push(b);
                    true
                }),
            Err(Error::Device | Error::Instruction(_))
        ));
        assert!(bytes.is_empty());
    }
    // Bypass the fifth poll with a store while the sink refuses all bytes.
    assert!(matches!(
        Rom::reset(&patch(RESET + 4 + 4 * 20, 0x84040008))
            .unwrap()
            .enter_with_sink(22, |_| false),
        Err(Error::Device)
    ));
}

#[test]
fn no_user_mmio_or_failed_service_output() {
    for word in [0x80009040, 0x84009048] {
        let (_, mut m) = Rom::reset(&patch(ROM.len() - 8, word))
            .unwrap()
            .enter(80)
            .unwrap();
        assert!(matches!(m.step(), Err(Failure::User(_))));
        m.drain_tx(|_| panic!("user output"));
    }
    for (pc, word) in [
        (28, 0x80840008),
        (40, 0x58000100),
        (44, 0x84040000),
        (44, 0x84040009),
    ] {
        let (_, mut m) = Rom::reset(&patch(40 + pc, word))
            .unwrap()
            .enter(80)
            .unwrap();
        m.step().unwrap();
        m.deliver_pending().unwrap();
        for _ in 0..12 {
            if m.step().is_err() {
                break;
            }
        }
        assert_eq!(m.phase(), Phase::Quarantine(Failure::Authority));
        m.drain_tx(|_| panic!("failed service emitted a byte"));
    }
}
