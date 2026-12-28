use super::*;
use crate::anka64::fabric::dma_request;
struct Rig {
    cancelling: bool,
    f: Fabric,
    cpu: [Anka64Core; 2],
    dev: DomainId,
    target: ObjectId,
    dma: ObjectId,
    other: ObjectId,
    ticket: usize,
    prior: Option<usize>,
    epoch: u64,
}
impl Rig {
    fn new() -> Self {
        let (mut f, text, _, d, a) = setup();
        let other_stack = f.alloc_object("second stack", 4096, ObjectKind::Memory);
        assert!(f.place_object(other_stack, 0x20000));
        let d2 = f.create_domain();
        f.grant(d2, other_stack, 0, 4096, Permissions::RW).unwrap();
        let mut b = Anka64Core::new(AgentId(1), d2);
        b.address_map.add(0, 4096, text);
        b.address_map.add(0x8000, 4096, other_stack);
        let mut asm = Asm64::new();
        asm.pframe(0);
        asm.pat(ins(Add, 8)).unwrap();
        asm.bcc(Cond::Al, -1);
        asm.punframe();
        asm.ret();
        let program = ValidatedPointerProgram::validate(
            &asm.to_bytes(),
            vec![FrameManifest {
                entry: 0,
                end: 20,
                size: 16,
                exits: vec![12],
                locals: vec![],
            }],
        )
        .unwrap();
        load_program(&mut f, &asm);
        seal_text(&mut f, text, d);
        f.grant(d2, text, 0, 4096, Permissions::RX).unwrap();
        f.configure_protected_atomics(limits(1, 1024)).unwrap();
        let mut cpu = [a, b];
        for c in &mut cpu {
            f.register_agent(c.agent, AgentKind::Cpu(CoreId(c.agent.0)), c.domain);
            c.admit_pointer_program(&mut f, program.clone(), 0, 0x8000, 0x9000)
                .unwrap();
            next(c, &mut f);
        }
        let dev = f.create_domain();
        f.register_agent(DMA0, AgentKind::Dma, dev);
        let other = f.alloc_object("backlogged", 8, ObjectKind::Memory);
        assert!(f.place_object(other, 0x50000));
        f.grant(dev, other, 0, 8, Permissions::RW).unwrap();
        Self {
            cancelling: false,
            f,
            cpu,
            dev,
            target: other,
            dma: other,
            other,
            ticket: 0,
            prior: None,
            epoch: 0,
        }
    }
    fn begin(&mut self) -> u64 {
        assert_eq!((self.value(), self.device()), (0, 0));
        let f = &mut self.f;
        self.target = f.alloc_object("PAT", 8, ObjectKind::Memory);
        self.dma = f.alloc_object("DMA", 8, ObjectKind::Memory);
        assert!(f.place_object(self.target, 0x30000) && f.place_object(self.dma, 0x40000));
        for (i, c) in self.cpu.iter_mut().enumerate() {
            f.grant(c.domain, self.target, 0, 8, Permissions(11))
                .unwrap();
            c.address_map.entries.retain(|m| m.virt_base != 0xa000);
            c.address_map.add(0xa000, 8, self.target);
            let scope = f.scoped_pointers.enter_scope_for(c.context_id).unwrap();
            c.register_local_pointer(f, scope, R0, 0xa000, 8, true)
                .unwrap();
            c.write_register(6, 1 << i);
        }
        self.epoch = self.cpu[0]
            .reserve_protected_atomic(f, 0, 8, Permissions(11), true)
            .unwrap();
        f.grant(self.dev, self.dma, 0, 8, Permissions::RW).unwrap();
        self.ticket = f.submit(
            dma_request(DMA0, self.dev, self.dma, 0, 8, AccessKind::Write),
            Some(77u64.to_le_bytes().to_vec()),
        );
        f.advance(self.ticket);
        f.advance(self.ticket);
        assert!(matches!(
            f.transaction(self.ticket).state,
            TxState::Prepared
        ));
        if let Some(last) = self.prior {
            f.advance(last);
            assert_eq!(self.device(), 0);
        }
        self.epoch
    }
    fn pause(&mut self) {
        self.cpu[0].enter_event(EventFrame {
            return_pc: 4,
            return_privilege: Privilege::User,
            interrupts_were_enabled: true,
            cause: EventCause::TimerInterrupt,
        });
    }
    fn resume(&mut self) {
        assert_eq!(self.cpu[0].event_return(), Some(4));
    }
    fn other(&mut self, v: u64) {
        self.f
            .execute_write(
                dma_request(DMA0, self.dev, self.other, 0, 8, AccessKind::Write),
                v.to_le_bytes().to_vec(),
            )
            .unwrap();
        assert_eq!(self.f.read_physical(0x50000, 8), &v.to_le_bytes());
    }
    fn value(&self) -> u64 {
        u64::from_le_bytes(self.f.read_physical(0x30000, 8).try_into().unwrap())
    }
    fn device(&self) -> u64 {
        u64::from_le_bytes(self.f.read_physical(0x40000, 8).try_into().unwrap())
    }
    fn execute(&mut self, i: usize) -> Option<u64> {
        let c = &mut self.cpu[i];
        let before = (c.r, c.pointer_pairs, c.pc, self.f.atomic_progress());
        match c.step(&mut self.f) {
            StepResult::Continue => {
                let old = c.r[4];
                next(c, &mut self.f);
                Some(old)
            }
            StepResult::Fault(r) => {
                assert_eq!(r.reason, FaultReason::NoCapability);
                assert_eq!(
                    before,
                    (c.r, c.pointer_pairs, c.pc, self.f.atomic_progress())
                );
                None
            }
            _ => panic!("unexpected stop"),
        }
    }
    fn revoke(&mut self, epoch: u64) {
        self.f.revoke_atomic_grant(epoch).unwrap();
    }
    fn cancel(&mut self) {
        assert!(!self.cancelling);
        assert!(matches!(
            self.f.transaction(self.ticket).state,
            TxState::Prepared
        ));
        self.cancelling = true;
    }
    fn finish(&mut self, complete: bool) {
        assert!(std::mem::take(&mut self.cancelling));
        assert!(matches!(
            self.f.transaction(self.ticket).state,
            TxState::Prepared
        ));
        if !complete {
            self.f.revoke(self.dma);
        }
        self.f.advance(self.ticket);
        let result = self.f.transaction(self.ticket).state;
        assert!(matches!(
            (complete, result),
            (true, TxState::Committed) | (false, TxState::Faulted)
        ));
        self.prior = Some(self.ticket);
    }
    fn retire(&mut self, pending: u8) -> bool {
        if matches!(self.f.transaction(self.ticket).state, TxState::Prepared) || pending != 0 {
            return false;
        }
        self.f.destroy_object(self.target);
        self.f.destroy_object(self.dma);
        self.f.write_physical(0x40000, &[0; 8]);
        assert_eq!(self.f.atomic_progress().unwrap().cells, 0);
        true
    }
    fn late(&mut self) {
        self.f.advance(self.ticket);
        assert!(self.f.revoke_atomic_grant(self.epoch).is_err());
    }
}
