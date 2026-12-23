//! Reference-only device schedules. Each fixture owns a single DMA buffer.
//! A move is a trusted harness intervention, never a guest request.
use anka::anka64::{
    block::{BlockController, BlockRequest, BlockStorage, SubmitResult},
    fabric::Fabric,
    nic::{NicController, NicRxRequest, NicRxSubmitResult, NicTxRequest, NicTxSubmitResult},
    placement::{PhysicalPlacementManager, PlacementError},
    state::{AgentId, DeviceCompletionStatus, ObjectKind, Permissions, RequesterKey, TxState},
};

#[derive(Debug, Copy, Clone, PartialEq)]
enum Port {
    Rx,
    Tx,
    Block,
}
#[derive(Debug, Copy, Clone, PartialEq)]
enum Action {
    Manager,
    MoveEarly,
    MovePrepared,
    Revoke,
    Destroy,
    Reuse,
    MoveLate,
}

const OLD: u64 = 0x1000;
const NEW: u64 = 0x2000;
const N: usize = 512;

fn schedule(port: Port, action: Action) -> bool {
    let mut fabric = Fabric::new(0x4000);
    let mut pm = PhysicalPlacementManager::new(OLD, 0x2000).unwrap();
    let obj = fabric.alloc_object("dma", N as u64, ObjectKind::Memory);
    let extent = pm.allocate_and_place_object(&mut fabric, obj).unwrap();
    assert_eq!(extent.base, OLD);
    fabric.write_physical(OLD, &[0x11; N]);
    fabric.write_physical(NEW, &[0x22; N]);
    let source_domain = fabric.create_domain();
    let aid = fabric.alloc_authority_id().unwrap();
    let permission = if port == Port::Tx {
        Permissions::READ
    } else {
        Permissions::WRITE
    };
    fabric
        .grant_with_authority_id(source_domain, obj, 0, N as u64, permission, aid)
        .unwrap();
    let requester = RequesterKey {
        slot: 0,
        generation: 0,
    };
    let mut nic = NicController::new(AgentId(90));
    let mut storage = BlockStorage::new(1, N as u64);
    assert!(storage.write_block(0, &[0x33; N]));
    let mut disk = BlockController::new(storage, 1, AgentId(100));
    match port {
        Port::Rx => {
            assert!(nic.inject_rx(&[0x33; N]));
            assert!(matches!(
                nic.submit_rx(
                    NicRxRequest {
                        requester,
                        target_object: obj,
                        target_offset: 0,
                        source_domain,
                        source_authority_id: aid,
                        delegation_id: None
                    },
                    &mut fabric
                ),
                NicRxSubmitResult::Accepted(_)
            ));
        }
        Port::Tx => assert!(matches!(
            nic.submit_tx(
                NicTxRequest {
                    requester,
                    source_object: obj,
                    source_offset: 0,
                    source_domain,
                    frame_len: N as u64,
                    source_authority_id: aid,
                    delegation_id: None
                },
                &mut fabric
            ),
            NicTxSubmitResult::Accepted(_)
        )),
        Port::Block => assert!(matches!(
            disk.submit(
                BlockRequest {
                    block_number: 0,
                    requester,
                    target_object: obj,
                    target_offset: 0,
                    source_domain,
                    source_authority_id: Some(aid),
                    delegation_id: None
                },
                &mut fabric
            ),
            SubmitResult::Accepted(_)
        )),
    }
    // The first device tick submits exactly one transaction and authorizes it.
    // The controller, not the test, drives every Fabric advance.
    let tick = |f: &mut Fabric, n: &mut NicController, d: &mut BlockController| match port {
        Port::Block => d.tick(f),
        _ => n.tick(f),
    };
    tick(&mut fabric, &mut nic, &mut disk);
    assert_eq!(fabric.transaction(0).state, TxState::Authorized);
    if action == Action::MoveEarly {
        assert!(fabric.move_object(obj, NEW));
    }
    tick(&mut fabric, &mut nic, &mut disk);
    assert_eq!(fabric.transaction(0).state, TxState::Prepared);
    assert_eq!(
        fabric.transaction(0).physical_address,
        fabric.physical_base(obj)
    );
    assert_eq!(nic.completion_count() + disk.completion_count(), 0);
    match action {
        Action::Manager => {
            let free = pm.free_bytes();
            assert_eq!(
                pm.allocate_and_place_object(&mut fabric, obj),
                Err(PlacementError::ObjectAlreadyPlaced)
            );
            assert_eq!(
                pm.release_unplaced(&fabric, obj),
                Err(PlacementError::ObjectStillPlaced)
            );
            assert_eq!(pm.free_bytes(), free);
            assert_eq!(pm.allocated_extent(obj), Some(extent));
            assert_eq!(fabric.physical_base(obj), Some(OLD));
        }
        Action::MovePrepared => {
            assert!(fabric.move_object(obj, NEW));
            // A direct Fabric move did not update the manager's reservation.
            assert_eq!(pm.allocated_extent(obj), Some(extent));
        }
        Action::Revoke => fabric.revoke(obj),
        Action::Destroy | Action::Reuse => {
            fabric.destroy_object(obj);
            assert_eq!(pm.release_unplaced(&fabric, obj), Ok(extent));
            if action == Action::Reuse {
                // Fresh identity at the same address. Scrub before initialization.
                let fresh = fabric.alloc_object("replacement", N as u64, ObjectKind::Memory);
                assert_ne!(fresh, obj);
                assert_eq!(
                    pm.allocate_and_place_object(&mut fabric, fresh)
                        .unwrap()
                        .base,
                    OLD
                );
                fabric.zero_physical(OLD, extent.size);
                assert!(fabric.initialize_object(fresh, 0, &[0x44; N]));
            }
        }
        _ => {}
    }
    let live = fabric.physical_base(obj);
    if matches!(action, Action::MoveEarly | Action::MovePrepared) {
        assert_eq!(live, Some(NEW));
    }
    tick(&mut fabric, &mut nic, &mut disk);
    if action == Action::MoveLate {
        assert!(fabric.move_object(obj, NEW));
    }
    let status = if port == Port::Block {
        disk.consume_completion().unwrap().status
    } else {
        let c = nic.consume_completion().unwrap();
        assert_eq!(
            c.transferred_len,
            if c.status == DeviceCompletionStatus::Success {
                N as u64
            } else {
                0
            }
        );
        c.status
    };
    assert_eq!(nic.completion_count() + disk.completion_count(), 0);
    let success = status == DeviceCompletionStatus::Success;
    if matches!(action, Action::Revoke | Action::Destroy | Action::Reuse) {
        assert!(matches!(status, DeviceCompletionStatus::DmaFault(_)));
    } else if action != Action::MovePrepared {
        assert!(success);
    }
    assert_eq!(
        fabric.transaction(0).state,
        if success {
            TxState::Committed
        } else {
            TxState::Faulted
        }
    );
    // Inspect the device's actual output or the entire DMA destination.
    let effect = if !success {
        None
    } else if port == Port::Tx {
        let bytes = nic.take_tx().unwrap();
        if bytes == [0x11; N] {
            Some(OLD)
        } else {
            assert_eq!(bytes, [0x22; N]);
            Some(NEW)
        }
    } else if fabric.read_physical(OLD, N as u64) == [0x33; N] {
        Some(OLD)
    } else {
        Some(NEW)
    };
    assert_eq!(nic.tx_frame_count(), 0);
    let original = if action == Action::Reuse { 0x44 } else { 0x11 };
    for (base, marker) in [(OLD, original), (NEW, 0x22)] {
        let byte = if port != Port::Tx && effect == Some(base) {
            0x33
        } else {
            marker
        };
        assert_eq!(fabric.read_physical(base, N as u64), &[byte; N]);
    }
    println!("{port:?} {action:?} {status:?} live={live:?} effect={effect:?}");
    success && effect != live
}

const PORTS: [Port; 3] = [Port::Rx, Port::Tx, Port::Block];

#[test]
fn device_lifecycle_controls() {
    for port in PORTS {
        for action in [
            Action::Manager,
            Action::MoveEarly,
            Action::Revoke,
            Action::Destroy,
            Action::Reuse,
            Action::MoveLate,
        ] {
            assert!(!schedule(port, action));
        }
    }
}

#[test]
#[ignore = "Anka b1c0b09 allows a trusted move between DMA preparation and commit"]
fn device_move_must_revalidate_or_fault() {
    let stale = PORTS
        .into_iter()
        .filter(|&p| schedule(p, Action::MovePrepared))
        .count();
    assert_eq!(stale, 0, "device completions with old placement");
}
