//! Probe the sibling Anka reference, not the standalone MCPUR-2 build.
//! One object and two distinct backing patterns make the selected span visible.
//! Move changes placement only. These markers do not model copying object bytes.
use anka::anka64::{
    fabric::{dma_request, request, Fabric},
    state::{AccessKind, AgentId, Event, FaultReason, ObjectKind, Permissions, TxState, Width},
};

const OLD: u64 = 0x1000;
const NEW: u64 = 0x2000;
const OFFSET: u64 = 8;
const PAYLOAD: u8 = 0x33;

#[derive(Clone, Copy, Debug)]
enum Change {
    Stationary,
    BeforeTranslation,
    Prepared,
    RevokePrepared,
    AfterCommit,
}

fn probe(kind: AccessKind, dma: bool, change: Change) -> bool {
    use Change::*;
    let mut f = Fabric::new(0x3000);
    let obj = f.alloc_object("placement", 64, ObjectKind::Memory);
    let domain = f.create_domain();
    assert!(f.place_object(obj, OLD));
    f.write_physical(OLD, &[0x11; 64]);
    f.write_physical(NEW, &[0x22; 64]);
    let perms = if kind == AccessKind::Fetch {
        assert!(f.seal_object(obj));
        Permissions::RX
    } else {
        Permissions::RW
    };
    f.grant(domain, obj, 0, 64, perms).unwrap();
    let req = if dma {
        dma_request(AgentId(2), domain, obj, OFFSET, 13, kind)
    } else {
        request(AgentId(1), domain, obj, OFFSET, Width::Word, kind)
    };
    let len = req.length as usize;
    let write = kind == AccessKind::Write;
    let idx = f.submit(req, write.then(|| vec![PAYLOAD; len]));
    let step = Event::Advance(idx);
    let relocate = Event::Move(obj, NEW);
    f.advance(idx);
    assert_eq!(f.transaction(idx).state, TxState::Authorized);
    if matches!(change, BeforeTranslation) {
        f.run_schedule(&[relocate.clone()]);
    }
    f.advance(idx);
    let tx = f.transaction(idx);
    assert_eq!(tx.state, TxState::Prepared);
    let prepared = tx.physical_address.unwrap();
    assert_eq!(Some(prepared), f.translate(obj, OFFSET));
    if matches!(change, Prepared | RevokePrepared) {
        f.run_schedule(&[relocate.clone()]);
    }
    if matches!(change, RevokePrepared) {
        f.run_schedule(&[Event::Revoke(obj)]);
    }
    let moved = matches!(change, BeforeTranslation | Prepared | RevokePrepared);
    let live = if moved { NEW } else { OLD } + OFFSET;
    assert_eq!(f.translate(obj, OFFSET), Some(live));
    f.run_schedule(&[step]);
    if matches!(change, AfterCommit) {
        f.run_schedule(&[relocate]);
        assert_eq!(f.translate(obj, OFFSET), Some(NEW + OFFSET));
    }
    let tx = f.transaction(idx);
    let committed = tx.state == TxState::Committed;
    if matches!(change, RevokePrepared) {
        assert_eq!(
            tx.fault.as_ref().unwrap().reason,
            FaultReason::StaleGeneration
        );
    }
    if !committed {
        assert_eq!(tx.state, TxState::Faulted);
        assert!(matches!(change, Prepared | RevokePrepared));
        assert!(tx.fault.is_some());
        assert!(tx.read_data.is_none());
    } else {
        assert!(!matches!(change, RevokePrepared));
    }

    // Determine the effect independently from the transaction address field.
    // Check the complete spans and guard bytes on both pages.
    let old = f.read_physical(OLD, 64);
    let new = f.read_physical(NEW, 64);
    let observed = if !committed {
        None
    } else if write {
        assert!(tx.read_data.is_none());
        Some(if old[OFFSET as usize] == PAYLOAD {
            OLD
        } else {
            NEW
        })
    } else {
        let data = tx.read_data.as_deref().unwrap();
        assert_eq!(data.len(), len);
        assert!(data.iter().all(|&b| b == data[0]));
        Some(match data[0] {
            0x11 => OLD,
            0x22 => NEW,
            _ => panic!("unexpected read marker"),
        })
    };
    for (base, bytes, marker) in [(OLD, old, 0x11), (NEW, new, 0x22)] {
        let mut expected = [marker; 64];
        if write && observed == Some(base) {
            expected[OFFSET as usize..OFFSET as usize + len].fill(PAYLOAD);
        }
        assert_eq!(bytes, expected);
    }
    let stale = observed.is_some_and(|addr| addr + OFFSET != live);
    let effect = observed.map_or_else(
        || "fault".to_owned(),
        |base| format!("{:#x}", base + OFFSET),
    );
    println!("{kind:?} len={len} {change:?} prepared={prepared:#x} live={live:#x} effect={effect} stale={stale}");
    stale
}

fn cases(change: Change) -> usize {
    use AccessKind::*;
    [
        (Write, false),
        (Read, false),
        (Fetch, false),
        (Write, true),
        (Read, true),
    ]
    .into_iter()
    .filter(|&(kind, dma)| probe(kind, dma, change))
    .count()
}

#[test]
fn placement_controls() {
    use Change::*;
    for change in [Stationary, BeforeTranslation, RevokePrepared, AfterCommit] {
        assert_eq!(cases(change), 0);
    }
}

// Opt-in upstream conformance check. Keep the safety requirement even when
// the reference disagrees so an upstream fix can make this test pass.
#[test]
#[ignore = "Anka b1c0b09 retains a prepared translation across a move"]
fn prepared_move_must_revalidate_or_fault() {
    assert_eq!(cases(Change::Prepared), 0, "stale placement effects");
}
