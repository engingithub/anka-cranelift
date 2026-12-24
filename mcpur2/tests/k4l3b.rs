use mcpur2::boot::entry::{resources::Resources, Failure};
const SWITCH: &[u8] = include_bytes!("../../docs/evidence/k4l3b/switch.bin");
const MAPS: &[u8] = include_bytes!("../../docs/evidence/k4l3b/maps.bin");
const SMALL: &[u8] = include_bytes!("../../docs/evidence/k4l3b/small.bin");
const LARGE: &[u8] = include_bytes!("../../docs/evidence/k4l3b/large.bin");

fn replay(image: &[u8], limits: [usize; 4], steps: usize, events: &[[u64; 4]]) {
    let mut b = Resources::new(image, limits).unwrap();
    let mut observed = vec![];
    for i in 0..steps {
        let user = b.active();
        b.step().unwrap_or_else(|e| {
            panic!("at step {i} active={user} {:?} {e:?}", &b.registers()[..21])
        });
        if user != 0 && b.active() == 0 {
            observed.push(<[u64; 4]>::try_from(&b.registers()[12..16]).unwrap());
        }
    }
    assert!(b.halted());
    assert_eq!(observed, events);
    assert_eq!(b.step(), Err(Failure::Stopped));
}

#[test]
fn timer_private_stacks_pending_read_and_trap_restore() {
    replay(
        SWITCH,
        [4, 2, 4, 2],
        523,
        &[[1, 10, 5, 11], [2, 12, 9, 0], [2, 13, 5, 11], [3, 14, 9, 0]],
    );
}
#[test]
fn independently_sized_tables_reject_overflow_and_abort_cleanly() {
    replay(SMALL, [3, 2, 4, 1], 238, &[]);
    replay(LARGE, [5, 4, 8, 3], 410, &[]);
}
#[test]
fn mapped_fetch_and_single_span_access() {
    replay(MAPS, [2, 1, 5, 1], 461, &[[3, 6, 5, 42], [3, 11, 10, 0]]);
}
fn bad(words: &[u32], expected: Failure) {
    let rom: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut b = Resources::new(&rom, [1; 4]).unwrap();
    for _ in 1..words.len() {
        b.step().unwrap();
    }
    assert_eq!(b.step(), Err(expected));
    assert!(b.halted());
}
#[test]
fn supervisor_cannot_forge_event_or_return_state() {
    for i in 11..=20 {
        bad(
            &[0x5b005000, 0x58000001, 0x84300000 | i * 8],
            Failure::Authority,
        );
    }
    bad(&[0xe8000000], Failure::Handler(0xe8000000));
    bad(
        &[0x5b005000, 0x58000001, 0x84300008, 0x84300000, 0xf8000000],
        Failure::Continuation,
    );
}
#[test]
fn invalid_capacities_fail_at_reset() {
    for i in 0..4 {
        for n in [0, 4097] {
            let mut limits = [1; 4];
            limits[i] = n;
            assert!(matches!(
                Resources::new(SWITCH, limits),
                Err(Failure::Input)
            ));
        }
    }
}
