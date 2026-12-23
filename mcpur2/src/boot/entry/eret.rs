//! SH04 for a single scalar caller. Only the supervisor service decoder
//! can issue ERET. No caller-supplied address or host restore API exists.
use super::*;

const USER_STACK_BASE: u64 = 0x1000;

impl Machine {
    pub(super) fn service_step(&mut self, source: impl FnOnce() -> Rx) -> Result<Trace, Failure> {
        let k = &mut self.kernel;
        let mut instruction = k.cpu.fetch(&mut k.bank.code).map_err(Failure::Fetch)?;
        let mut store = None;
        match instruction.word >> 26 {
            0x3a => self.eret()?,
            _ if self.handoff.is_some() && handoff::Handoff::contains(&k.cpu, instruction.word) => {
                self.authenticate(self.header.ok_or(Failure::Authority)?)?;
                store = self
                    .handoff
                    .as_mut()
                    .ok_or(Failure::Data)?
                    .access(&mut self.kernel.cpu, &mut instruction)?;
            }
            _ if common::kernel_stack_op(&k.cpu, instruction.word) => {
                self.authenticate(self.header.ok_or(Failure::Authority)?)?;
                let k = &mut self.kernel;
                store = common::memory_word(
                    &mut k.cpu,
                    &mut k.bank.stack,
                    STACK_BASE,
                    &mut instruction,
                )?;
            }
            0x20 => self.read_request(&mut instruction, source)?,
            0x21 => return self.interrupt_store(instruction),
            0x3e => {
                instruction = k
                    .cpu
                    .scalar(instruction)
                    .map_err(|_| Failure::Handler(instruction.word))?;
                self.phase = Phase::Halted;
            }
            _ => common::execute(&mut k.cpu, &k.bank.code, &mut instruction)?,
        }
        if let Some((rd, _)) = instruction.write {
            self.written |= 1 << rd;
        }
        Ok(Trace {
            domain: self.kernel.descriptor.domain,
            instruction,
            after: self.phase,
            store,
        })
    }

    // The fixed profile has one protected event slot and no nested
    // handler frames and no guest authority to edit the protected header.
    pub(super) fn authenticate(&self, h: Header) -> Result<(), Failure> {
        if self.phase != Phase::Service
            || self.kernel.interrupts_enabled
            || h.event == 0
            || h.event != self.last_event
            || h.context != self.context
            || self.protected != Some(h)
            || self.header != Some(h)
            || (h.user_domain, h.user_map) != (self.user_domain(), self.user_domain())
            || h.handler.domain == h.user_domain
            || self.kernel.bank.slot.as_ref() != Some(&self.user)
        {
            return Err(Failure::Authority);
        }
        if !self.valid(h) {
            return Err(Failure::Destination);
        }
        Ok(())
    }

    // Supervisor-only event aperture. Only the frozen argument is readable.
    // Neither mutable live user registers nor the host choose an outcome.
    fn read_request(
        &mut self,
        step: &mut Step,
        source: impl FnOnce() -> Rx,
    ) -> Result<(), Failure> {
        let h = self.header.ok_or(Failure::Authority)?;
        self.authenticate(h)?;
        let word = step.word;
        let rd = ((word >> 22) & 15) as usize;
        let base = self.kernel.cpu.registers[((word >> 18) & 15) as usize];
        let disp = (((word << 14) as i32) >> 14) as i64;
        let addr = base.checked_add_signed(disp).ok_or(Failure::Authority)?;
        let value = match addr {
            0x9068 | 0x9070 | 0x9080..=0x90f8
                if addr & 7 == 0
                    && self.integrated()
                    && !self.irq.secondary
                    && h.cause == Cause::Trap(7) =>
            {
                self.request_word(addr)?
            }
            uart::READY => self.uart.ready(),
            uart::RX => self.uart.receive(source)?,
            0x9020 => h.cause.code(),
            0x9030 if self.child().is_some() || h.cause == Cause::Timer => {
                u64::from(self.irq.secondary)
            }
            0x9028 if h.cause == Cause::Trap(self.policy.trap) => {
                if self.user.tagged(0) {
                    return Err(Failure::Authority);
                }
                self.kernel
                    .bank
                    .slot
                    .as_ref()
                    .ok_or(Failure::Authority)?
                    .registers[0]
            }
            _ => return Err(Failure::Authority),
        };
        self.kernel.cpu.registers[rd] = value;
        self.kernel.cpu.pc += 4;

        step.write = Some((rd, value));
        Ok(())
    }

    fn guard(&self, h: Header) -> Result<(), Failure> {
        self.authenticate(h)?;
        let expected = match h.cause {
            Cause::Trap(_) => self.user.pc.checked_add(4),
            Cause::Illegal | Cause::Timer | Cause::Device => Some(self.user.pc),
        };
        if expected != Some(h.return_pc) {
            return Err(Failure::Destination);
        }
        self.target(h, h.return_pc, self.user.registers[SP], self.irq.secondary)?;
        if self.child().is_some() {
            self.validate_schedule(h.cause)?;
        }
        if self.irq.switch {
            let other = self.irq.other.as_ref().ok_or(Failure::Authority)?;
            if (self.child().is_none() && h.cause != Cause::Timer) || other.context == self.context
            {
                return Err(Failure::Authority);
            }
            if let Some(pair) = &self.pair {
                return pair.validate_incoming(self.irq.secondary, other);
            }
            self.target(
                h,
                other.cpu.pc,
                other.cpu.registers[SP],
                !self.irq.secondary,
            )?;
        }
        Ok(())
    }

    pub(super) fn target(
        &self,
        h: Header,
        pc: u64,
        sp: u64,
        secondary: bool,
    ) -> Result<(), Failure> {
        if pc & 3 != 0 {
            return Err(Failure::Destination);
        }
        let offset = usize::try_from(pc).map_err(|_| Failure::Destination)?;
        self.text
            .preflight(Port::Cpu, h.code_generation, Access::Fetch, offset, 4)
            .map_err(|_| Failure::Destination)?;
        // A descending user stack must still admit its next full word.
        let stack = self.stack.as_ref().ok_or(Failure::Destination)?;
        if self.pair.is_none()
            && self.irq.other.is_some()
            && ((secondary && sp > 0x1800) || (!secondary && sp <= 0x1800))
        {
            return Err(Failure::Destination);
        }
        if sp & 7 != 0 {
            return Err(Failure::Destination);
        }
        let off = sp
            .checked_sub(USER_STACK_BASE + 8)
            .and_then(|x| usize::try_from(x).ok())
            .ok_or(Failure::Destination)?;
        stack
            .preflight(
                Port::Cpu,
                h.stack_generation.ok_or(Failure::Destination)?,
                Access::Write,
                off,
                8,
            )
            .map_err(|_| Failure::Destination)?;
        Ok(())
    }

    fn eret(&mut self) -> Result<(), Failure> {
        if self.kernel.cpu.call_depth() != 0 {
            return Err(Failure::Authority);
        }
        let h = self.header.ok_or(Failure::Authority)?;
        self.guard(h)?;
        let mut staged = self
            .kernel
            .bank
            .slot
            .as_ref()
            .ok_or(Failure::Authority)?
            .clone();
        staged.pc = h.return_pc;
        if h.cause == Cause::Trap(self.policy.trap) {
            for rd in 0..13 {
                if self.written & self.policy.lanes & (1 << rd) != 0 {
                    staged.clear_kind(rd);
                    staged.registers[rd] = self.kernel.cpu.registers[rd];
                }
            }
        }

        // Exclusive issue freezes the register sources, descriptor and
        // policy. Exercise loss of a grant at the final boundary in tests.
        #[cfg(test)]
        if self.injection == Some(Failure::Publication) {
            self.text.revoke();
        }
        self.guard(h).map_err(|_| Failure::Publication)?;
        // No fallible operation after this point. Timer state belongs
        // to the machine and is never restored from the saved image.
        if self.irq.switch {
            let other = self.irq.other.as_mut().ok_or(Failure::Authority)?;
            std::mem::swap(&mut staged, &mut other.cpu);
            std::mem::swap(&mut self.context, &mut other.context);
            std::mem::swap(&mut self.user_interrupts, &mut other.enabled);
            if let Some(pair) = &mut self.pair {
                std::mem::swap(&mut self.text, &mut pair.text);
                std::mem::swap(&mut self.stack, &mut pair.stack);
                pair.saved = other.clone();
            }
            if self.irq.secondary {
                if let Some(slot) = self.handoff.as_mut().and_then(|h| h.child.as_mut()) {
                    slot.stopped = true;
                }
            }
            self.irq.secondary = !self.irq.secondary;
            self.irq.switch = false;
        } else {
            self.user_interrupts = h.interrupts_enabled;
        }
        self.user = staged;
        self.kernel.bank.slot = None;
        self.header = None;
        self.protected = None;
        self.written = 0;
        self.phase = Phase::User;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fault;
    const TRAP: u32 = 0xe4000007;
    const ST: u32 = 0x87fffff8;
    const ERET: u32 = 0xe8000000;
    const HALT: u32 = 0xf8000000;
    fn image(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    fn launch(user: &[u8], handler: &[u32], sp: u64, mapped: bool, p: ReturnPolicy) -> Machine {
        let b = Board::provision(&image(handler), 9).unwrap();
        let d = b.descriptor();
        let mut regs = std::array::from_fn(|i| 100 + i as u64);
        regs[SP] = sp;
        b.launch_with_policy(
            d,
            user,
            regs,
            Flags {
                z: false,
                n: true,
                c: true,
                v: true,
            },
            mapped,
            p,
        )
        .unwrap()
    }
    fn service(m: &mut Machine) {
        assert_eq!(m.step().unwrap().after, Phase::Vector);
        assert_eq!(m.step().unwrap().after, Phase::Service);
        m.post_timer();
    }
    fn fixture() -> Machine {
        let mut m = launch(
            &image(&[TRAP, HALT]),
            &[ST, ERET],
            0x2000,
            true,
            ReturnPolicy::default(),
        );
        service(&mut m);
        m
    }
    fn rejected(mut m: Machine, why: Failure) {
        let frame = m.kernel.bank.slot.clone();
        let header = m.header;
        let pc = m.kernel.cpu.pc;
        let user = m.user.clone();
        assert_eq!(m.step(), Err(why));
        assert_eq!(m.phase(), Phase::Quarantine(why));
        assert!(m.active().is_none());
        let code = m.kernel.bank.code.clone();
        assert_eq!(m.step(), Err(why));
        assert_eq!(m.kernel.bank.code, code);
        assert_eq!(m.kernel.cpu.pc, pc);
        assert_eq!(m.user, user);
        assert_eq!(m.kernel.bank.slot, frame);
        assert_eq!(m.header, header);
        assert!(m.timer_pending());
    }

    #[test]
    fn receive_authenticates_before_consuming_input() {
        let mut m = launch(
            &image(&[TRAP, HALT]),
            &[ST, 0x58409020, 0x80040058, ERET],
            0x2000,
            true,
            ReturnPolicy::default(),
        );
        service(&mut m);
        m.step().unwrap();
        m.header.as_mut().unwrap().context ^= 1;
        let before = m.kernel.cpu.clone();
        assert_eq!(
            m.step_with_rx(|| panic!("forged event consumed input"))
                .err(),
            Some(Failure::Authority)
        );
        assert_eq!(m.kernel.cpu, before);
    }

    #[test]
    fn event_read_requires_intact_frame() {
        for stale in [false, true] {
            let mut m = launch(
                &image(&[TRAP, HALT]),
                &[ST, 0x58009020, 0x80800000, ERET],
                0x2000,
                true,
                ReturnPolicy::default(),
            );
            service(&mut m);
            m.step().unwrap();
            let cpu = m.kernel.cpu.clone();
            if stale {
                m.text.revoke();
            } else {
                m.header.as_mut().unwrap().context ^= 1;
            }
            let reason = if stale {
                Failure::Destination
            } else {
                Failure::Authority
            };
            assert_eq!(m.step(), Err(reason));
            assert_eq!(m.kernel.cpu, cpu);
            assert_eq!(m.phase(), Phase::Quarantine(reason));
            assert!(m.saved().is_some());
        }
    }

    #[test]
    fn consume_once_and_fetch_normally() {
        let mut m = fixture();
        let text = m.text.clone();
        let stack = m.stack.clone();
        let mut expected = m.saved().unwrap().1.clone();
        expected.pc = 4;
        let trace = m.step().unwrap();
        assert_eq!((trace.after, trace.instruction.word), (Phase::User, ERET));
        assert_eq!(m.active(), Some((&expected, true)));
        assert!(m.saved().is_none() && m.kernel.bank.slot.is_none() && m.protected.is_none());
        assert!(m.timer_pending());
        assert_eq!(m.text, text);
        assert_eq!(m.stack, stack);
        let halt = m.step().unwrap();
        assert_eq!(
            (
                halt.after,
                halt.instruction.ticket,
                halt.instruction.address
            ),
            (Phase::Halted, 2, 0x5004)
        );
        let mut m = fixture();
        m.step().unwrap();
        m.text.revoke();
        assert_eq!(m.step(), Err(Failure::User(Stop::FetchFault(Fault::Stale))));
        assert!(m.saved().is_none());
    }

    #[test]
    fn filter_written_scalar_results() {
        for (trap, lanes) in [(7, 0), (7, 1), (7, 0x1fff), (8, 0x1fff)] {
            // Write R0, R12 and FP. ADDI changes the supervisor flags.
            let p = ReturnPolicy {
                trap,
                lanes,
                start_masked: true,
            };
            let mut m = launch(
                &image(&[TRAP, HALT]),
                &[ST, 0x5800002a, 0x43000001, 0x5b400001, ERET],
                0x1008,
                true,
                p,
            );
            let mut expected = m.user.clone();
            service(&mut m);
            for _ in 0..3 {
                m.step().unwrap();
            }
            assert_eq!(m.kernel.cpu.registers[13], 1);
            m.step().unwrap();
            expected.pc = 4;
            if trap == 7 && lanes & 1 != 0 {
                expected.registers[0] = 42;
            }
            if trap == 7 && lanes & 4096 != 0 {
                expected.registers[12] = 43;
            }
            assert_eq!(m.active(), Some((&expected, false)));
            assert!(m.timer_pending());
        }
        for rd in 13..16 {
            let b = Board::provision(&image(&[ST, ERET]), 1).unwrap();
            let d = b.descriptor();
            let p = ReturnPolicy {
                lanes: 1 << rd,
                ..Default::default()
            };
            assert!(matches!(
                b.launch_with_policy(d, &image(&[TRAP]), [0; 16], Flags::default(), true, p),
                Err(BootError::ResultPolicy)
            ));
        }
    }

    #[test]
    fn reject_revoked_or_unfetchable_target() {
        for bytes in 4..8 {
            let mut m = launch(
                &image(&[TRAP, HALT])[..bytes],
                &[ST, ERET],
                0x2000,
                true,
                ReturnPolicy::default(),
            );
            service(&mut m);
            rejected(m, Failure::Destination);
        }
        for (sp, mapped) in [
            (0x1000, true),
            (0x1009, true),
            (0x2008, true),
            (0x2000, false),
            (u64::MAX - 7, true),
        ] {
            let mut m = launch(
                &image(&[TRAP, HALT]),
                &[ST, ERET],
                sp,
                mapped,
                ReturnPolicy::default(),
            );
            service(&mut m);
            rejected(m, Failure::Destination);
        }
        let mut m = fixture();
        m.text.revoke();
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.text.sealed = false;
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.stack.as_mut().unwrap().revoke();
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.stack.as_mut().unwrap().sealed = true;
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.kernel.bank.stack.revoke();
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.text.issue(Port::Dma, 1, Access::Read, 0, 4).unwrap();
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.text.last[0] = u64::MAX;
        rejected(m, Failure::Destination);
    }

    #[test]
    fn reject_wrong_authority_or_modified_image() {
        let mut m = fixture();
        m.header.as_mut().unwrap().return_pc = 0;
        rejected(m, Failure::Authority);
        let mut m = fixture();
        m.kernel.bank.slot.as_mut().unwrap().registers[1] ^= 1;
        rejected(m, Failure::Authority);
        let mut m = fixture();
        m.kernel.interrupts_enabled = true;
        rejected(m, Failure::Authority);
        let mut m = fixture();
        m.kernel.bank.incarnation += 1;
        rejected(m, Failure::Destination);
        let mut m = fixture();
        m.last_event += 1;
        rejected(m, Failure::Authority);
        let mut m = fixture();
        m.kernel.bank.slot = None;
        rejected(m, Failure::Authority);
        let mut m = fixture();
        m.phase = Phase::User;
        assert_eq!(m.eret(), Err(Failure::Authority));
        assert!(m.saved().is_some());
        // Same event, board IDs, bytes and register values. Only context differs.
        let other = fixture();
        let mut m = fixture();
        m.protected = other.protected;
        m.header = other.header;
        m.kernel.bank.slot = other.kernel.bank.slot;
        rejected(m, Failure::Authority);
    }

    #[test]
    fn publication_rechecks_grants() {
        let mut m = fixture();
        m.injection = Some(Failure::Publication);
        rejected(m, Failure::Publication);
    }

    #[test]
    fn user_replay_and_reused_slot() {
        let mut m = launch(
            &image(&[TRAP, TRAP, ERET]),
            &[ST, ERET],
            0x2000,
            true,
            ReturnPolicy::default(),
        );
        service(&mut m);
        let old = m.header;
        m.step().unwrap();
        service(&mut m);
        assert_eq!(m.saved().unwrap().0.event, 2);
        assert_eq!(m.saved().unwrap().0.return_pc, 8);
        assert_ne!(m.header, old);
        m.step().unwrap();
        assert_eq!(m.step(), Err(Failure::Authority));
        assert!(m.saved().is_none());
    }
}
