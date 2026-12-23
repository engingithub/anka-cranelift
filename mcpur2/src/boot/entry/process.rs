//! ROM2 binds each slot to immutable physical windows and a unique
//! allocation identity. The protected copy is separate from the candidate
//! register state presented to ERET, including when both PCs coincide.
use super::{interrupts::Suspended, *};
use crate::Fault;

pub(super) struct Pair {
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
        let origin = if secondary { 0xa000 } else { 0x5000 };
        if context != expected
            || text.owner != Some(expected)
            || stack.owner != Some(expected)
            || text.origin != origin
            || stack.origin != origin + 0x2000
        {
            return Err(Failure::Authority);
        }
        // These fixed-placement objects are created once at generation 1.
        // Reallocation or migration needs a new authenticated mapping.
        if !ready(text)
            || !ready(stack)
            || !text.sealed
            || stack.sealed
            || text.generation() != 1
            || stack.generation() != 1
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
            .preflight(Port::Cpu, 1, Access::Fetch, pc, 4)
            .map_err(|_| Failure::Destination)?;
        self.stack
            .as_ref()
            .ok_or(Failure::Authority)?
            .preflight(Port::Cpu, 1, Access::Write, off, 8)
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

    // Only aligned scalar LD/ST in the active process stack window.
    // Guest addresses never select a physical bank or a different owner.
    pub(super) fn stack_access(&mut self, mut step: Step) -> Result<Trace, Failure> {
        let word = step.word;
        let rd = ((word >> 22) & 15) as usize;
        let base = self.user.registers[((word >> 18) & 15) as usize];
        let disp = (((word << 14) as i32) >> 14) as i64;
        let offset = base
            .checked_add_signed(disp)
            .and_then(|n| n.checked_sub(0x1000))
            .filter(|n| n & 7 == 0)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(Failure::Stack)?;
        let f = self.stack.as_mut().ok_or(Failure::Stack)?;
        let write = word >> 26 == 0x21;
        let access = if write { Access::Write } else { Access::Read };
        let fault = |_: Fault| Failure::Stack;
        let ticket = f.issue(Port::Cpu, 1, access, offset, 8).map_err(fault)?;
        let addr = f.prepare(ticket).map_err(fault)?;
        let mut store = None;
        if write {
            let value = self.user.registers[rd];
            f.finish(ticket, Some(&value.to_le_bytes()))
                .map_err(fault)?;
            store = Some((addr, value));
        } else {
            let bytes = f.finish(ticket, None).map_err(fault)?;
            let value = u64::from_le_bytes(bytes.try_into().map_err(|_| Failure::Stack)?);
            self.user.registers[rd] = value;
            step.write = Some((rd, value));
        }
        self.user.pc += 4;
        Ok(Trace {
            domain: self.user_domain(),
            instruction: step,
            after: self.phase,
            store,
        })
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
