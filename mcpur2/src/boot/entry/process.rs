//! ROM2 binds each slot to immutable physical windows and a unique
//! allocation identity. The protected copy is separate from the candidate
//! register state presented to ERET, including when both PCs coincide.
use super::{interrupts::Suspended, *};

pub(super) struct Pair {
    generations: [u64; 2],
    child_origin: usize,
    owners: [u64; 2],
    pub text: Fabric,
    pub stack: Option<Fabric>,
    pub saved: Suspended,
}

impl Pair {
    fn verify(
        &self,
        secondary: bool,
        context: u64,
        text: &Fabric,
        stack: Option<&Fabric>,
    ) -> Result<(), Failure> {
        let expected = self.owners[secondary as usize];
        let stack = stack.ok_or(Failure::Authority)?;
        let origin = if secondary { self.child_origin } else { 0x5000 };
        if context != expected
            || text.owner != Some(expected)
            || stack.owner != Some(expected)
            || text.origin != origin
            || stack.origin != origin + 0x2000
        {
            return Err(Failure::Authority);
        }
        let generation = self.generations[secondary as usize];
        if !ready(text)
            || !ready(stack)
            || !text.sealed
            || stack.sealed
            || text.generation() != generation
            || stack.generation() != generation
        {
            return Err(Failure::Destination);
        }
        Ok(())
    }

    pub fn validate_incoming(&self, current: bool, other: &Suspended) -> Result<(), Failure> {
        if other != &self.saved {
            return Err(Failure::Authority);
        }
        self.verify(!current, other.context, &self.text, self.stack.as_ref())?;
        let pc = other.cpu.pc;
        let sp = other.cpu.registers[SP];
        if pc & 3 != 0 || sp & 7 != 0 {
            return Err(Failure::Destination);
        }
        let pc = usize::try_from(pc).map_err(|_| Failure::Destination)?;
        let off = sp
            .checked_sub(0x1008)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(Failure::Destination)?;
        self.text
            .preflight(
                Port::Cpu,
                self.generations[usize::from(!current)],
                Access::Fetch,
                pc,
                4,
            )
            .map_err(|_| Failure::Destination)?;
        self.stack
            .as_ref()
            .ok_or(Failure::Authority)?
            .preflight(
                Port::Cpu,
                self.generations[usize::from(!current)],
                Access::Write,
                off,
                8,
            )
            .map_err(|_| Failure::Destination)?;
        Ok(())
    }
}

impl Machine {
    pub fn user_domain(&self) -> u64 {
        if self.pair.is_some() && self.irq.secondary {
            3
        } else {
            2
        }
    }

    pub(super) fn install_peer(&mut self, mut text: Fabric, entry: u64) -> Result<(), rom::Error> {
        let context = Self::allocate_context().map_err(rom::Error::Boot)?;
        let mut cpu = Cpu::new(entry, text.generation());
        cpu.registers[SP] = 0x2000;
        let saved = Suspended {
            context,
            cpu,
            enabled: true,
        };
        let mut stack = user_stack(0);
        text.origin = 0xa000;
        stack.origin = 0xc000;
        text.owner = Some(context);
        stack.owner = Some(context);
        self.text.owner = Some(self.context);
        self.stack.as_mut().ok_or(rom::Error::Stack)?.owner = Some(self.context);
        let pair = Pair {
            generations: [1, 1],
            child_origin: 0xa000,
            owners: [self.context, context],
            text,
            stack: Some(stack),
            saved: saved.clone(),
        };
        pair.validate_incoming(false, &saved)
            .map_err(|_| rom::Error::Entry)?;
        self.irq.other = Some(saved);
        self.pair = Some(pair);
        Ok(())
    }

    pub(super) fn verify_active(&self) -> Result<(), Failure> {
        if self.child().is_some() && self.irq.secondary {
            if self.pair.is_none() {
                return Err(Failure::Authority);
            }
        } else {
            self.verify_pool()?;
        }
        if let Some(pair) = &self.pair {
            pair.verify(
                self.irq.secondary,
                self.context,
                &self.text,
                self.stack.as_ref(),
            )?;
        }
        Ok(())
    }
}

// ROM3 v3 has an empty child window, never a preinstalled peer.
// The guest owns the queue and wait status. Hardware keeps the lifetime,
// stopped bit and transaction high water marks out of guest RAM.
pub(super) const CONTROL: u64 = 0x9060;
pub(super) struct ChildSlot {
    template: Fabric,
    generation: u32,
    pub stopped: bool,
    last: [[u64; 2]; 2],
}
impl ChildSlot {
    pub fn new(template: Fabric) -> Self {
        Self {
            template,
            generation: 1,
            stopped: false,
            last: [[0; 2]; 2],
        }
    }
}

impl Machine {
    pub(super) fn child(&self) -> Option<&ChildSlot> {
        self.handoff.as_ref()?.child.as_ref()
    }

    // The child profile permits scalar constants and exit. An attempted
    // privileged instruction is a synchronous event, never a host exit.
    pub(super) fn child_step(&mut self, mut step: Step) -> Result<Trace, Failure> {
        // The final word is a guard. A trap needs a valid continuation
        // even though the guest normally terminates the caller.
        if step.word == 0xe4000007 && step.pc < 12 {
            self.enter(Cause::Trap(7))?;
        } else if step.pc < 12 && step.word >> 18 == 0x58000000 >> 18 {
            step = self.user.scalar(step).map_err(Failure::User)?;
        } else {
            self.enter(Cause::Illegal)?;
        }
        Ok(Trace {
            domain: self.user_domain(),
            instruction: step,
            after: self.phase,
            store: None,
        })
    }

    pub(super) fn process_command(&mut self, cause: Cause, cmd: u64) -> Result<(), Failure> {
        let slot = self.child().ok_or(Failure::Authority)?;
        let g = u64::from(slot.generation);
        if cmd >> 8 != g || self.irq.switch {
            return Err(Failure::Authority);
        }
        let syscall = cause == Cause::Trap(self.policy.trap);
        match cmd as u8 {
            op @ (1 | 3)
                if syscall
                    && !self.irq.secondary
                    && self.pair.is_none()
                    && self.irq.other.is_none()
                    && !slot.stopped =>
            {
                let mut text = slot.template.clone();
                if !ready(&text) || !text.sealed {
                    return Err(Failure::Authority);
                }
                let mut stack = user_stack(0);
                let context = Self::allocate_context().map_err(|_| Failure::Exhausted)?;
                for (bank, origin, last) in [
                    (&mut text, 0xc000, slot.last[0]),
                    (&mut stack, 0xe000, slot.last[1]),
                ] {
                    bank.owner = Some(context);
                    bank.origin = origin;
                    bank.generation = g;
                    bank.last = last;
                }
                let mut cpu = Cpu::new(if op == 1 { 0 } else { 4 }, g);
                cpu.registers[SP] = 0x2000;
                let saved = Suspended {
                    context,
                    cpu,
                    enabled: true,
                };
                let pair = Pair {
                    owners: [self.context, context],
                    generations: [self.text.generation(), g],
                    child_origin: 0xc000,
                    text,
                    stack: Some(stack),
                    saved: saved.clone(),
                };
                pair.validate_incoming(false, &saved)?;
                self.irq.other = Some(saved);
                self.pair = Some(pair);
            }
            2 if !self.irq.secondary
                && !slot.stopped
                && self.pair.is_some()
                && (syscall || cause == Cause::Timer) =>
            {
                self.irq.switch = true
            }
            5 if self.irq.secondary && (syscall || cause == Cause::Illegal) => {
                self.irq.switch = true
            }
            4 if !self.irq.secondary && syscall && slot.stopped => {
                let next = slot.generation.checked_add(1).ok_or(Failure::Exhausted)?;
                let pair = self.pair.as_ref().ok_or(Failure::Authority)?;
                pair.validate_incoming(false, self.irq.other.as_ref().ok_or(Failure::Authority)?)?;
                if pair.generations[1] != g {
                    return Err(Failure::Authority);
                }
                // Stage both releases before making the window available.
                let mut text = pair.text.clone();
                let mut stack = pair.stack.clone().ok_or(Failure::Authority)?;
                for bank in [&mut text, &mut stack] {
                    bank.destroy();
                    bank.release().map_err(|_| Failure::Authority)?;
                }
                let slot = self
                    .handoff
                    .as_mut()
                    .and_then(|h| h.child.as_mut())
                    .ok_or(Failure::Authority)?;
                slot.last = [text.last, stack.last];
                slot.generation = next;
                slot.stopped = false;
                self.irq.other = None;
                self.pair = None;
            }
            _ => return Err(Failure::Authority),
        }
        Ok(())
    }

    // Called twice by the ERET guard. A fault cannot retry or silently
    // resume. Only a validated stop-and-switch can leave a child event.
    pub(super) fn validate_schedule(&self, cause: Cause) -> Result<(), Failure> {
        let slot = self.child().ok_or(Failure::Authority)?;
        if self.irq.secondary
            && (!self.irq.switch
                || slot.stopped
                || !matches!(cause, Cause::Illegal | Cause::Trap(7)))
        {
            return Err(Failure::Authority);
        }
        if self.irq.switch {
            let pair = self.pair.as_ref().ok_or(Failure::Authority)?;
            if !self
                .pool()
                .is_some_and(|p| p.published(pair.generations[0]))
                || slot.stopped
                || pair.generations[1] != u64::from(slot.generation)
                || pair.child_origin != 0xc000
            {
                return Err(Failure::Authority);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Equal PCs, SPs, code bytes, boot numbers and generations make the
    // protected owner identity the only way to distinguish two launches.
    fn staged() -> Machine {
        let handler = [
            0x87fffff8u32,
            0x58409030,
            0x58000001,
            0x84040000,
            0xe8000000,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
        let board = Board::provision(&handler, 1).unwrap();
        let d = board.descriptor();
        let code = 0xf8000000u32.to_le_bytes();
        let mut regs = [0; 16];
        regs[SP] = 0x2000;
        let mut m = board
            .launch(d, &code, regs, Flags::default(), true)
            .unwrap();
        m.install_peer(Fabric::sealed_code(&code).unwrap(), 0)
            .unwrap();
        m.post_timer();
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
        for _ in 0..4 {
            m.step().unwrap();
        }
        assert!(m.irq.switch);
        m.post_device();
        m
    }

    fn reject(mut m: Machine, why: Failure) {
        let owner = m.context_id();
        let saved = m.saved().map(|(h, c)| (h, c.clone()));
        let peer = m.irq.other.clone();
        let live = m.stack.clone();
        let parked = m.pair.as_ref().unwrap().stack.clone();
        assert_eq!(m.step(), Err(why));
        assert_eq!(m.phase(), Phase::Quarantine(why));
        assert_eq!(m.step(), Err(why));
        assert!(m.active().is_none() && m.device_pending());
        assert_eq!((m.context_id(), m.context_slot()), (owner, 0));
        assert_eq!(m.saved().map(|(h, c)| (h, c.clone())), saved);
        assert_eq!(m.irq.other, peer);
        assert_eq!(m.stack, live);
        assert_eq!(m.pair.unwrap().stack, parked);
    }

    #[test]
    fn foreign_saved_state_is_rejected() {
        let mut m = staged();
        let foreign = staged();
        assert_eq!(
            m.irq.other.as_ref().unwrap().cpu,
            foreign.irq.other.as_ref().unwrap().cpu
        );
        m.irq.other = foreign.irq.other;
        reject(m, Failure::Authority);
        let mut m = staged();
        m.irq.other.as_mut().unwrap().cpu.registers[0] = 42;
        reject(m, Failure::Authority);
        let mut m = staged();
        m.irq.other.as_mut().unwrap().enabled = false;
        reject(m, Failure::Authority);
        let mut m = staged();
        let foreign = staged();
        m.irq.other = foreign.irq.other;
        m.pair.as_mut().unwrap().saved = foreign.pair.unwrap().saved;
        reject(m, Failure::Authority);
    }

    #[test]
    fn reject_foreign_map_and_stale_grant() {
        let mut m = staged();
        m.pair.as_mut().unwrap().text = staged().pair.unwrap().text;
        reject(m, Failure::Authority);
        let mut m = staged();
        m.pair.as_mut().unwrap().stack = staged().pair.unwrap().stack;
        reject(m, Failure::Authority);
        let mut m = staged();
        m.pair.as_mut().unwrap().text.revoke();
        reject(m, Failure::Destination);
        let mut m = staged();
        m.pair.as_mut().unwrap().stack.as_mut().unwrap().revoke();
        reject(m, Failure::Destination);
        let mut m = staged();
        m.pair.as_mut().unwrap().text.last[0] = u64::MAX;
        reject(m, Failure::Destination);
        let mut m = staged();
        m.pair
            .as_mut()
            .unwrap()
            .stack
            .as_mut()
            .unwrap()
            .issue(Port::Dma, 1, Access::Read, 0, 8)
            .unwrap();
        reject(m, Failure::Destination);
    }

    #[test]
    fn old_process_event_cannot_return_from_new_process() {
        let mut m = staged();
        let old = m.header.unwrap();
        let old_slot = m.kernel.bank.slot.clone();
        m.step().unwrap();
        assert_eq!(m.user_domain(), 3);
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Device)));
        m.step().unwrap();
        assert_eq!(m.header.unwrap().user_map, 3);
        // Attempt to use A's header and saved image at B's ERET.
        m.header = Some(old);
        m.kernel.bank.slot = old_slot;
        m.kernel.cpu.pc = 16;
        assert_eq!(m.step(), Err(Failure::Authority));
        assert_eq!(m.context_slot(), 1);
        assert!(m.active().is_none());
    }

    #[test]
    fn active_map_checked_before_fetch() {
        let mut m = staged();
        m.step().unwrap();
        m.text.owner = Some(m.irq.other.as_ref().unwrap().context);
        let prior = m.text.clone();
        assert_eq!(m.step(), Err(Failure::Authority));
        assert_eq!(m.text, prior);
    }
}

#[cfg(test)]
mod lifecycle {
    use super::*;
    use crate::Fault;
    fn launch() -> Machine {
        DevelopmentBoard::schedule()
            .reset(include_bytes!("../../../evidence/schedule.rom"))
            .unwrap()
            .enter(65)
            .unwrap()
            .1
    }
    fn until(m: &mut Machine, command: u64) {
        for _ in 0..240 {
            m.deliver_pending().unwrap();
            if m.step().unwrap().store == Some((CONTROL as usize, command)) {
                return;
            }
        }
        panic!("missing process command {command:x}");
    }
    #[test]
    fn reject_stale_queue_and_stopped_dispatch() {
        let mut m = launch();
        assert!(m.pair.is_none() && m.irq.other.is_none());
        until(&mut m, 0x101);
        for cmd in [0x101, 0x103, 0x104, 0x105, 0x202] {
            assert!(m.process_command(Cause::Trap(7), cmd).is_err());
        }
        until(&mut m, 0x105);
        assert!(m.process_command(Cause::Illegal, 0x105).is_err());
        m.step().unwrap();
        assert!(m.child().unwrap().stopped);
        assert!(m.process_command(Cause::Timer, 0x102).is_err());
        until(&mut m, 0x203);
        assert!(m.process_command(Cause::Timer, 0x102).is_err());
        assert!(!m.irq.switch);
    }

    #[test]
    fn pin_and_delayed_reply_across_two_lifetimes() {
        for port in [Port::Cpu, Port::Dma] {
            let mut m = launch();
            until(&mut m, 0x105);
            m.step().unwrap();
            let stack = m.pair.as_mut().unwrap().stack.as_mut().unwrap();
            let old = stack.issue(port, 1, Access::Write, 0, 8).unwrap();
            assert!(m.process_command(Cause::Trap(7), 0x104).is_err());
            assert_eq!(m.child().unwrap().generation, 1);
            let stack = m.pair.as_mut().unwrap().stack.as_mut().unwrap();
            stack.prepare(old).unwrap();
            stack.finish(old, Some(&[9; 8])).unwrap();
            until(&mut m, 0x203);
            let stack = m.pair.as_mut().unwrap().stack.as_mut().unwrap();
            assert!(stack.images()[0].data.iter().all(|b| *b == 0));
            let new = stack.issue(port, 2, Access::Write, 0, 8).unwrap();
            assert!(new.number() > old.number());
            stack.prepare(new).unwrap();
            assert_eq!(stack.finish(old, Some(&[7; 8])), Err(Fault::Stale));
            stack.finish(new, Some(&[3; 8])).unwrap();
        }
    }

    #[test]
    fn failed_return_keeps_both_contexts() {
        for mode in 0..6 {
            let mut m = launch();
            until(&mut m, 0x105);
            let parent = m.irq.other.clone();
            let child = m.context;
            match mode {
                0 => m.pair.as_mut().unwrap().text.revoke(),
                1 => m.irq.switch = false,
                2 => m.injection = Some(Failure::Publication),
                3 => {
                    m.handoff
                        .as_mut()
                        .unwrap()
                        .child
                        .as_mut()
                        .unwrap()
                        .generation += 1
                }
                4 => m.handoff.as_mut().unwrap().pool = Some(grants::Pool::new()),
                _ => m.pair.as_mut().unwrap().stack.as_mut().unwrap().owner = Some(child),
            }
            assert!(m.step().is_err(), "{mode}");
            assert!(matches!(m.phase, Phase::Quarantine(_)));
            assert_eq!(m.irq.other, parent);
            assert_eq!(m.context, child);
            assert_eq!(m.saved().unwrap().0.cause, Cause::Illegal);
            assert!(!m.child().unwrap().stopped);
        }
    }
}
