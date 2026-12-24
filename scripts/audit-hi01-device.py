"""Test request retirement and controller replacement in a staged Anka copy."""
from pathlib import Path
import runpy

run = runpy.run_path(str(Path(__file__).with_name("audit-hi01-initial-authority.py")))["run"]

NIC = """
    #[test]
    fn hi01_rx_retirement_and_fault_recovery() {
        for fault in [false, true] {
            let (mut f, dom, obj, aid) = dma_fixture(0x1000);
            let base = f.domain_count();
            let mut nic = NicController::new(NIC_AGENT);
            let addr = f.translate(obj, 0).unwrap();
            let before = f.read_physical(addr, 64).to_vec();
            assert!(nic.inject_rx(&[0x5a; 64]));
            let NicRxSubmitResult::Accepted(h) = nic.submit_rx(request(dom,obj,aid), &mut f)
                else {panic!("RX refused")};
            assert_eq!(f.domain_count(), base + 1);
            nic.tick(&mut f);
            nic.tick(&mut f);
            assert_eq!(f.transaction(0).state, TxState::Prepared);
            assert_eq!(nic.completion_count(), 0);
            if fault { f.revoke(obj); }
            nic.tick(&mut f);
            assert_eq!(f.domain_count(), base);
            let c = nic.consume_completion().unwrap();
            assert_eq!(c.handle, h);
            assert!(nic.consume_completion().is_none());
            if fault {
                assert!(matches!(c.status, DeviceCompletionStatus::DmaFault(_)));
                assert_eq!(f.read_physical(addr,64), before.as_slice());
                assert_eq!(c.transferred_len, 0);
            } else {
                assert_eq!(c.status, DeviceCompletionStatus::Success);
                assert_eq!(f.read_physical(addr,64), &[0x5a;64]);
            }
            // Same controller, independently granted buffer and fresh request.
            let next = f.alloc_object("next",512,ObjectKind::Memory);
            assert!(f.place_object(next,0x9000));
            let id = f.alloc_authority_id().unwrap();
            f.grant_with_authority_id(dom,next,0,512,Permissions::WRITE,id).unwrap();
            assert!(nic.inject_rx(&[0x33;64]));
            let NicRxSubmitResult::Accepted(new) = nic.submit_rx(request(dom,next,id), &mut f)
                else {panic!("new RX refused")};
            assert_eq!(new.slot,h.slot);
            assert_eq!(new.generation,h.generation+1);
            for _ in 0..3 {nic.tick(&mut f);}
            let c = nic.consume_completion().unwrap();
            assert_eq!(c.handle,new);
            assert_eq!(c.status,DeviceCompletionStatus::Success);
            assert_eq!(f.read_physical(0x9000,64), &[0x33;64]);
            assert_eq!(f.domain_count(),base);
        }
    }

    #[test]
    fn hi01_rx_withdraw_request_domain_at_each_tick() {
        // Trusted test intervention only. No guest cancellation API is assumed.
        for ticks in 0..=3 {
            let (mut f, dom, obj, aid) = dma_fixture(0x1000);
            let mut nic = NicController::new(NIC_AGENT);
            assert!(nic.inject_rx(&[0x55;64]));
            let NicRxSubmitResult::Accepted(h) = nic.submit_rx(request(dom,obj,aid), &mut f)
                else {panic!("RX refused")};
            let dma = *f.domains.keys().find(|k| **k != dom).unwrap();
            for _ in 0..ticks {nic.tick(&mut f);}
            f.destroy_domain(dma);
            for _ in 0..4 {nic.tick(&mut f);}
            let c = nic.consume_completion().unwrap();
            assert_eq!(c.handle,h);
            assert!(nic.consume_completion().is_none());
            assert_eq!(f.domain_count(),1);
            let actual = f.read_physical(f.translate(obj,0).unwrap(),64);
            if ticks < 3 {
                assert!(matches!(c.status,DeviceCompletionStatus::DmaFault(_)));
                assert_eq!(actual,&[0;64]);
            } else {
                assert_eq!(c.status,DeviceCompletionStatus::Success);
                assert_eq!(actual,&[0x55;64]);
            }
        }
    }

    #[test]
    fn hi01_discarded_rx_controller_is_not_a_fence() {
        let (mut f, dom, obj, aid) = dma_fixture(0x1000);
        let base = f.domain_count();
        let mut nic = NicController::new(NIC_AGENT);
        assert!(nic.inject_rx(&[0x77;64]));
        assert!(matches!(nic.submit_rx(request(dom,obj,aid), &mut f), NicRxSubmitResult::Accepted(_)));
        nic.tick(&mut f);
        nic.tick(&mut f);
        assert_eq!(f.transaction(0).state, TxState::Prepared);
        drop(nic);
        assert_eq!(f.domain_count(),base+1);
        // Counterfactual reset with retained Fabric. Explicitly model late progress.
        f.advance(0);
        assert_eq!(f.transaction(0).state, TxState::Committed);
        assert_eq!(f.read_physical(f.translate(obj,0).unwrap(),64), &[0x77;64]);
        assert_eq!(f.domain_count(),base+1);
    }

"""

BLOCK = """
    #[test]
    fn hi01_discarded_block_controller_is_not_a_fence() {
        let (mut f,obj,dom) = dma_setup();
        let base = f.domain_count();
        let mut ctrl = BlockController::new(test_storage(),1,STORAGE_AGENT);
        ctrl.submit(make_request(1,obj,dom), &mut f);
        ctrl.tick(&mut f);
        ctrl.tick(&mut f);
        assert_eq!(f.transaction(0).state, TxState::Prepared);
        drop(ctrl);
        assert_eq!(f.domain_count(),base+1);
        f.advance(0);
        assert_eq!(f.transaction(0).state, TxState::Committed);
        assert_eq!(f.read_physical(0x2000,512), &[0xaa;512]);
        assert_eq!(f.domain_count(),base+1);
    }

"""

if __name__ == "__main__":
    run([("nic", "tx_committed_read_becomes_host_visible_only_after_commit", NIC),
         ("block", "p91b_two_slots_exhausted", BLOCK)],
        ["hi01_rx_withdraw", "hi01_rx_retirement", "hi01_discarded_rx", "hi01_discarded_block", "nic::tests::",
         "p91b_", "p91c_", "p91d_stale_requester", "p91e_stale_request", "p92c_", "p92d_",
         "p92e5_", "p92e7_", "p92f", "p93b4_", "p93e3_", "p93e4", "p107_event_protected_block"])
