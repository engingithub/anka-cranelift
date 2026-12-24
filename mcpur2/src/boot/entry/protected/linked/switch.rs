//! Only the bank selector is writable by supervisor software. The image
//! stays with its own Fabric objects across preemption. The private event
//! record also covers CALL→PFRAME and PUNFRAME→RET, when frame and return
//! depths deliberately differ from their ordinary relationship.
use super::*;

struct Saved {
    trap: bool,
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
    users: [Option<Linked>; 2],
    saved: [Option<Saved>; 2],
}
impl Jobs {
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
        self.saved[i - 1] = Some(Saved {
            trap,
            cpu: u.cpu.clone(),
            live: u.live.clone(),
            pending: u.pending,
            leaving: u.leaving,
            generations: [u.code.generation(), u.stack.generation()],
        });
        Ok(())
    }
    pub(crate) fn resume(&mut self, i: usize) -> Result<(), Failure> {
        let u = self.user(i).ok_or(Failure::Authority)?;
        let event = self.saved[i - 1].as_ref().ok_or(Failure::Continuation)?;
        if event.trap || !event.matches(u, i) {
            return Err(Failure::Continuation);
        }
        self.saved[i - 1] = None;
        Ok(())
    }
    pub(crate) fn discard(&mut self, i: usize) -> Result<(), Failure> {
        let event = self.saved[i - 1].as_ref().ok_or(Failure::Continuation)?;
        let u = self.users[i - 1].as_mut().ok_or(Failure::Authority)?;
        if !event.trap || !event.matches(u, i) {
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
}
