"""Check FM15/FM16 retention assumptions at Anka's real device boundaries."""
from pathlib import Path
import runpy

run = runpy.run_path(str(Path(__file__).with_name("audit-hi01-initial-authority.py")))["run"]

TESTS = """
    #[test]
    fn hi01_replacement_rx_across_progress_boundaries() {
        // Keep the old binding alive for retirement. Only register the new
        // controller. No guest detach API or production hot swap is assumed.
        for ticks in 0..=3 {
            let (mut k, p, old, data) = nic_rx_base();
            let dev = k.install_device_capability(p,old.object,DeviceRights::NIC_RX).unwrap();
            let buf = k.install_capability(p,data,0,512,Permissions::WRITE).unwrap();
            let base = k.fabric.domain_count();
            assert!(k.inject_nic_rx(old,&[0x61;64]));
            issue_nic_rx(&mut k,p,dev,buf);
            let key = k.processes[p].io_wait.as_ref().unwrap().request;
            for _ in 0..ticks { k.tick_devices(p); }
            let new = k.register_nic_device(super::super::nic::NicController::new(AgentId(301))).unwrap();
            assert_ne!(old,new);
            assert_eq!(k.processes[p].io_wait.as_ref().unwrap().request,key);
            assert_eq!(k.fabric.domain_count(),base + usize::from(ticks < 3));
            for _ in 0..4 { k.tick_devices(p); }
            assert_eq!(k.device_registry.lookup(old).unwrap().controller.completion_count(),1);
            assert_eq!(k.device_registry.lookup(new).unwrap().controller.completion_count(),0);
            k.drain_completions();
            k.drain_completions();
            assert!(k.processes[p].io_wait.is_none());
            assert!(k.processes[p].core.event_frames.is_empty());
            assert_eq!(k.processes[p].core.r[R1 as usize],64);
            assert_eq!(k.fabric.domain_count(),base);
            let addr = k.fabric.translate(data,0).unwrap();
            assert_eq!(k.fabric.read_physical(addr,64),&[0x61;64]);
        }
    }

    #[test]
    fn hi01_replacement_rx_completion_gap() {
        let (mut k,p,old,data) = nic_rx_base();
        let dev = k.install_device_capability(p,old.object,DeviceRights::NIC_RX).unwrap();
        let buf = k.install_capability(p,data,0,512,Permissions::WRITE).unwrap();
        let base = k.fabric.domain_count();
        assert!(k.inject_nic_rx(old,&[0x62;64]));
        issue_nic_rx(&mut k,p,dev,buf);
        let key = k.processes[p].io_wait.as_ref().unwrap().request;
        for _ in 0..3 { k.tick_devices(p); }
        // Model losing the volatile result between dequeue and routing.
        // Today's drain runs under an exclusive kernel borrow.
        let c = k.device_registry.lookup_mut(old).unwrap().controller.consume_completion().unwrap();
        assert_eq!(c.handle(),key.request);
        assert_eq!(k.fabric.domain_count(),base);
        k.register_nic_device(super::super::nic::NicController::new(AgentId(301))).unwrap();
        for _ in 0..8 { k.tick_devices(p); k.drain_completions(); }
        assert_eq!(k.processes[p].io_wait.as_ref().unwrap().request,key);
        assert_eq!(k.processes[p].core.event_frames.len(),1);
        let addr = k.fabric.translate(data,0).unwrap();
        assert_eq!(k.fabric.read_physical(addr,64),&[0x62;64]);
    }

    #[test]
    fn hi01_replacement_block_completion_gap() {
        for lose in [false,true] {
            let (mut k,client,driver,dev,buf,_) = async_submit_setup();
            let p = driver.slot;
            let base = k.fabric.domain_count();
            assert_eq!(do_async_submit(&mut k,p,&dev,0,&buf),0);
            let key = k.processes[p].async_requests[0].key;
            for _ in 0..10 { k.tick_devices(p); }
            assert_eq!(k.fabric.domain_count(),base);
            assert_eq!(k.device_registry.nonterminal_pair_request_count(&client,&driver),0);
            if lose {
                assert!(k.device_registry.lookup_mut(key.device).unwrap()
                    .controller.consume_completion().is_some());
            }
            let new = k.register_block_device(BlockController::new(
                super::super::block::BlockStorage::new(4,512),3,AgentId(101))).unwrap();
            assert_ne!(new,key.device);
            for _ in 0..8 { k.tick_devices(p); k.drain_completions(); }
            let entry = &k.processes[p].async_requests[0];
            assert_eq!(entry.key,key);
            assert_eq!(entry.completion.is_none(),lose);
        }
    }

    #[test]
    fn hi01_replacement_distinct_binding_does_not_order_writes() {
        for shared in [false,true] {
            let (mut k,_,driver,dev,buf,data) = async_submit_setup();
            let p = driver.slot;
            let base = k.fabric.domain_count();
            assert_eq!(do_async_submit(&mut k,p,&dev,0,&buf),0);
            let a = k.processes[p].async_requests[0].key;
            // Original block latency is three ticks. Stop before commit.
            for _ in 0..4 { k.tick_devices(p); }
            assert!(k.device_registry.lookup(a.device).unwrap().controller.has_autonomous_work());
            let mut storage = super::super::block::BlockStorage::new(4,512);
            storage.write_block(0,&[0xbb;512]);
            let new = k.register_block_device(BlockController::new(storage,1,AgentId(101))).unwrap();
            let next = k.install_device_capability(p,new.object,DeviceRights::SUBMIT_READ).unwrap();
            let target = if shared { data } else {
                let obj = k.fabric.alloc_object("replacement",512,ObjectKind::Memory);
                assert!(k.fabric.place_object(obj,0x300000));
                obj
            };
            let fresh = k.install_capability(p,target,0,512,Permissions::WRITE).unwrap();
            assert_eq!(do_async_submit(&mut k,p,&next,0,&fresh),0);
            let b = k.processes[p].async_requests[1].key;
            assert_eq!(a.request,b.request);
            assert_ne!(a.device,b.device);
            // Independent progress models a delayed old bus master.
            for _ in 0..4 {
                k.device_registry.lookup_mut(new).unwrap().controller.tick(&mut k.fabric);
            }
            k.drain_completions();
            assert!(k.processes[p].async_requests[0].completion.is_none());
            assert!(k.processes[p].async_requests[1].completion.is_some());
            let addr = k.fabric.translate(target,0).unwrap();
            assert_eq!(k.fabric.read_physical(addr,512),&[0xbb;512]);
            assert_eq!(k.fabric.domain_count(),base+1);
            for _ in 0..4 { k.tick_devices(p); }
            k.drain_completions();
            assert!(k.processes[p].async_requests.iter().all(|r|r.completion.is_some()));
            assert_eq!(k.fabric.domain_count(),base);
            let expected = if shared {0xaa} else {0xbb};
            assert_eq!(k.fabric.read_physical(addr,512),&[expected;512]);
            assert_eq!(k.fabric.read_physical(k.fabric.translate(data,0).unwrap(),512),&[0xaa;512]);
        }
    }

"""

if __name__ == "__main__":
    run([("os", "p93e4a_nic_rx_success_real_fabric_write_and_secondary_length", TESTS)],
        ["hi01_replacement_rx_across", "hi01_replacement_rx_completion",
         "hi01_replacement_block_completion", "hi01_replacement_distinct",
         "p92f5_", "p92f6_", "p93b4_", "p93e4a_", "p93e4b_"])
