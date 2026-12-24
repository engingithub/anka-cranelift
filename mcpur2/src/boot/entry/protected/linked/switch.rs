//! Only the bank selector is writable by supervisor software. The image
//! stays with its own Fabric objects across preemption. The private event
//! record also covers CALL→PFRAME and PUNFRAME→RET, when frame and return
//! depths deliberately differ from their ordinary relationship.
use super::*;

struct Saved {
    trap: bool,
    ticket: u64,
    reply: Option<[u64; 2]>,
    cpu: Cpu,
    live: Vec<Activation>,
    pending: Option<usize>,
    leaving: bool,
    generations: [u64; 2],
}
impl Saved {
    fn matches(&self, u: &Linked, owner: usize) -> bool {
        u.owner == owner as u64
            && self.cpu == u.cpu
            && self.live == u.live
            && self.pending == u.pending
            && self.leaving == u.leaving
            && self.generations == [u.code.generation(), u.stack.generation()]
    }
}
pub(crate) struct Jobs {
    serial: u64,
    reply_op: Option<u64>,
    users: [Option<Linked>; 2],
    saved: [Option<Saved>; 2],
}
impl Jobs {
    pub(crate) fn isolated(mut user: Linked) -> Self {
        user.owner = 1;
        Self {
            serial: 0,
            reply_op: None,
            users: [Some(user), None],
            saved: [None, None],
        }
    }
    pub(crate) fn admit(mut users: [Linked; 2]) -> Result<Self, Failure> {
        for (i, u) in users.iter_mut().enumerate() {
            if u.pending.is_none()
                || !u.live.is_empty()
                || u.cpu.call_depth() != 0
                || u.cpu.frame.is_some()
            {
                return Err(Failure::Input);
            }
            u.owner = (i + 1) as u64;
        }
        Ok(Self {
            serial: 0,
            reply_op: None,
            users: users.map(Some),
            saved: [None, None],
        })
    }
    pub(crate) fn user(&self, i: usize) -> Option<&Linked> {
        self.users.get(i.checked_sub(1)?)?.as_ref()
    }
    pub(crate) fn empty(&self) -> bool {
        self.users.iter().all(Option::is_none)
    }
    pub(crate) fn step(&mut self, i: usize) -> Result<(Step, bool), Failure> {
        if self.saved[i - 1].is_some() {
            return Err(Failure::Continuation);
        }
        let u = self.users[i - 1].as_mut().ok_or(Failure::Authority)?;
        let pc = u.cpu.pc as usize;
        if u.code.images()[0].data.get(pc..pc + 4) != Some(&0xe4000000u32.to_le_bytes()) {
            return Ok((u.step()?, false));
        }
        let a = u.live.last().ok_or(Failure::Authority)?;
        let l = &u.layouts[a.index];
        if u.leaving
            || u.pending.is_some()
            || u.cpu.pc < l.start
            || u.cpu.pc + 4 >= l.end
            || u.cpu.call_depth() + 1 != u.live.len()
            || u.cpu.tagged(0)
            || u.cpu
                .frame
                .as_ref()
                .is_none_or(|f| f.owner != u.owner || f.generation != u.stack.generation())
        {
            return Err(Failure::Authority);
        }
        let s = u.cpu.fetch(&mut u.code).map_err(Failure::Fetch)?;
        u.cpu.pc += 4;
        Ok((s, true))
    }
    pub(crate) fn suspend(&mut self, i: usize, trap: bool) -> Result<(), Failure> {
        let u = self.user(i).ok_or(Failure::Authority)?;
        if self.saved[i - 1].is_some() {
            return Err(Failure::Continuation);
        }
        let ticket = if trap && self.reply_op == Some(u.cpu.registers[0]) {
            self.serial.checked_add(1).ok_or(Failure::Continuation)?
        } else {
            0
        };
        self.saved[i - 1] = Some(Saved {
            ticket,
            reply: None,
            trap,
            cpu: u.cpu.clone(),
            live: u.live.clone(),
            pending: u.pending,
            leaving: u.leaving,
            generations: [u.code.generation(), u.stack.generation()],
        });
        self.serial = self.serial.max(ticket);
        Ok(())
    }
    pub(crate) fn configure(&mut self, args: [[u64; 6]; 2], op: u64) {
        self.reply_op = Some(op);
        for (u, a) in self.users.iter_mut().zip(args) {
            u.as_mut().unwrap().cpu.registers[..6].copy_from_slice(&a);
        }
    }
    pub(crate) fn ticket(&self, i: usize) -> u64 {
        self.saved[i - 1].as_ref().unwrap().ticket
    }
    // Completion cannot select a bank by ticket alone. Both identifiers
    // and the original saved activation must match before latching data.
    pub(crate) fn complete(
        &mut self,
        i: usize,
        ticket: u64,
        result: [u64; 2],
    ) -> Result<(), Failure> {
        let u = self.user(i).ok_or(Failure::Continuation)?;
        let ev = self.saved[i - 1].as_ref().ok_or(Failure::Continuation)?;
        if ticket == 0 || ticket != ev.ticket || !ev.trap || ev.reply.is_some() || !ev.matches(u, i)
        {
            return Err(Failure::Continuation);
        }
        self.saved[i - 1].as_mut().unwrap().reply = Some(result);
        Ok(())
    }
    pub(crate) fn resume(&mut self, i: usize) -> Result<(), Failure> {
        let u = self.user(i).ok_or(Failure::Authority)?;
        let event = self.saved[i - 1].as_ref().ok_or(Failure::Continuation)?;
        if event.trap != event.reply.is_some() || !event.matches(u, i) {
            return Err(Failure::Continuation);
        }
        if let Some([status, value]) = event.reply {
            let c = &mut self.users[i - 1].as_mut().unwrap().cpu;
            for r in 0..6 {
                c.clear_kind(r);
            }
            c.registers[..6].copy_from_slice(&[status, value, 0, 0, 0, 0]);
        }
        self.saved[i - 1] = None;
        Ok(())
    }
    pub(crate) fn discard(&mut self, i: usize) -> Result<(), Failure> {
        let event = self.saved[i - 1].as_ref().ok_or(Failure::Continuation)?;
        let u = self.users[i - 1].as_mut().ok_or(Failure::Authority)?;
        if !event.trap || event.ticket != 0 || !event.matches(u, i) {
            return Err(Failure::Continuation);
        }
        u.stack.destroy();
        u.stack.release().map_err(|_| Failure::Authority)?;
        self.users[i - 1] = None;
        self.saved[i - 1] = None;
        Ok(())
    }
}
impl Linked {
    pub fn authority(&self) -> (u8, usize, u64) {
        let mask = (0..6).fold(0, |m, i| m | ((self.cpu.tagged(2 * i) as u8) << i));
        (
            mask,
            self.live.len(),
            self.cpu.returns.last().map_or(0, |r| r.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const IMAGE: &[u8] = include_bytes!("../../../../../../docs/evidence/k4p/user.bin");
    fn parked() -> Jobs {
        let mut jobs = Jobs::admit(
            [41, 42].map(|v| Linked::load(&IMAGE[..76], &IMAGE[80..], 0, [v, v + 40]).unwrap()),
        )
        .unwrap();
        for i in 1..=2 {
            for _ in 0..10 {
                if jobs.user(i).unwrap().cpu.pc == 60 {
                    break;
                }
                jobs.step(i).unwrap();
            }
            assert_eq!(jobs.user(i).unwrap().cpu.pc, 60);
            jobs.suspend(i, false).unwrap();
        }
        jobs
    }
    #[test]
    fn protected_resume_checks_hidden_authority_before_consuming() {
        for fault in 0..8 {
            let mut jobs = parked();
            let u = jobs.users[0].as_mut().unwrap();
            match fault {
                0 => u.cpu.clear_kind(2),
                1 => u.stack.revoke(),
                2 => u.cpu.returns[0].0 = 32,
                3 => u.live[1].base += 16,
                4 => u.cpu.registers[SP] += 16,
                5 => u.code.revoke(),
                6 => jobs.saved.swap(0, 1),
                _ => jobs.users.swap(0, 1),
            }
            assert_eq!(jobs.resume(1), Err(Failure::Continuation));
            assert!(jobs.saved[0].is_some());
        }
        let mut jobs = parked();
        jobs.resume(1).unwrap();
        assert_eq!(jobs.resume(1), Err(Failure::Continuation));
    }

    #[test]
    fn reply_requires_an_unconsumed_matching_syscall() {
        let mut j = parked();
        assert_eq!(j.complete(1, 1, [0, 1]), Err(Failure::Continuation));
        for i in 1..=2 {
            j.resume(i).unwrap();
        }
        j.reply_op = Some(38);
        for i in 1..=2 {
            j.users[i - 1].as_mut().unwrap().cpu.registers[0] = 38;
            j.suspend(i, true).unwrap();
        }
        assert_eq!(j.resume(1), Err(Failure::Continuation));
        assert_eq!(j.discard(1), Err(Failure::Continuation));
        for id in [0, 2, 3] {
            assert_eq!(j.complete(1, id, [0, 1]), Err(Failure::Continuation));
        }
        j.complete(1, 1, [4, 0]).unwrap();
        assert_eq!(j.complete(1, 1, [0, 1]), Err(Failure::Continuation));
        j.resume(1).unwrap();
        assert_eq!(j.user(1).unwrap().cpu.registers[0], 4);
        assert_eq!(j.complete(1, 1, [0, 1]), Err(Failure::Continuation));
        j.users[1].as_mut().unwrap().stack.revoke();
        assert_eq!(j.complete(2, 2, [0, 1]), Err(Failure::Continuation));
        j.serial = u64::MAX;
        j.users[0].as_mut().unwrap().cpu.registers[0] = 38;
        assert_eq!(j.suspend(1, true), Err(Failure::Continuation));
    }
}
