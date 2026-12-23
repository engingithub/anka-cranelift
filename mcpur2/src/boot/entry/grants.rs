//! ADR 0008. A single delegated pair of fixed extents. The supervisor
//! chooses when to allocate, seal, map and retire. Neither the address,
//! allocation identity nor a completion ticket comes from the instruction.
use super::{rom::Error, *};
pub(super) const COMMAND: u64 = 0x9058;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Free,
    Staging,
    Sealed,
    Mapped,
    Revoked,
}

pub(super) struct Pool {
    state: State,
    generation: u32,
    banks: Option<(Fabric, Fabric)>,
    // Tickets have no lifetime field. Preserve both per-port high water
    // marks even across release so a late reply cannot hit a new pin.
    last: [[u64; 2]; 2],
}

impl Pool {
    // While init is parked, its banks sit in Pair rather than Machine.
    // Check the independent grant again before ERET publishes that pair.
    pub fn published(&self, generation: u64) -> bool {
        self.state == State::Mapped
            && self.banks.is_none()
            && u64::from(self.generation) == generation
    }

    pub fn new() -> Self {
        Self {
            state: State::Free,
            generation: 1,
            banks: None,
            last: [[0; 2]; 2],
        }
    }

    pub fn command(&mut self, cmd: u64, rom: &Fabric) -> Result<(), Error> {
        use State::*;
        if cmd >> 8 != u64::from(self.generation) {
            return Err(Error::Device);
        }
        let op = cmd as u8;
        if op == 1 {
            if self.state != Free || !ready(rom) || !rom.sealed {
                return Err(Error::Device);
            }
            let mut code = rom.clone();
            code.sealed = false;
            let mut stack = user_stack(0);
            code.last = self.last[0];
            stack.last = self.last[1];
            code.generation = self.generation.into();
            stack.generation = self.generation.into();
            self.banks = Some((code, stack));
            self.state = Staging;
            return Ok(());
        }
        let (code, stack) = self.banks.as_mut().ok_or(Error::Device)?;
        match (self.state, op) {
            (Staging, 2) if ready(code) && ready(stack) => {
                code.sealed = true;
                self.state = Sealed;
            }
            (Sealed, 3) if code.sealed && !stack.sealed => self.state = Mapped,
            (Staging | Sealed | Mapped, 4) => {
                code.destroy();
                stack.destroy();
                self.state = Revoked;
            }
            (Revoked, 5) => {
                let next = self.generation.checked_add(1).ok_or(Error::Device)?;
                // Stage both releases. A pin on the second bank must not
                // make the first bank reusable before the pair is quiet.
                for f in [&*code, &*stack] {
                    if f.gate != Gate::Open
                        || f.pins.iter().any(Option::is_some)
                        || f.stage != crate::Stage::Closing
                    {
                        return Err(Error::Device);
                    }
                }
                code.release().map_err(|_| Error::Device)?;
                stack.release().map_err(|_| Error::Device)?;
                self.last = [code.last, stack.last];
                self.banks = None;
                self.generation = next;
                self.state = Free;
            }
            _ => return Err(Error::Device),
        }
        Ok(())
    }

    pub fn take(&mut self) -> Result<(Fabric, Fabric), Error> {
        if self.state != State::Mapped {
            return Err(Error::Device);
        }
        let (code, stack) = self.banks.as_ref().ok_or(Error::Device)?;
        if !ready(code) || !ready(stack) || !code.sealed || stack.sealed {
            return Err(Error::Device);
        }
        self.banks.take().ok_or(Error::Device)
    }
}

impl Machine {
    pub(super) fn pool(&self) -> Option<&Pool> {
        self.handoff.as_ref()?.pool.as_ref()
    }
    pub(super) fn verify_pool(&self) -> Result<(), Failure> {
        let Some(pool) = self.pool() else {
            return Ok(());
        };
        let stack = self.stack.as_ref().ok_or(Failure::Authority)?;
        if pool.state != State::Mapped
            || pool.banks.is_some()
            || !self.text.sealed
            || stack.sealed
            || self.text.origin != 0x5000
            || stack.origin != 0x7000
            || [&self.text, stack].iter().any(|f| {
                f.owner != Some(self.context)
                    || !ready(f)
                    || f.generation() != u64::from(pool.generation)
            })
        {
            return Err(Failure::Authority);
        }
        Ok(())
    }
    // The caller's event must already have authenticated. Revoking its
    // live map is terminal for this one-process profile. ERET retains the
    // saved image in quarantine. No dead caller can request its own reuse.
    pub(super) fn revoke_map(&mut self, cmd: u64) -> Result<(), Failure> {
        self.verify_pool()?;
        let pool = self
            .handoff
            .as_mut()
            .and_then(|h| h.pool.as_mut())
            .ok_or(Failure::Authority)?;
        if cmd != (u64::from(pool.generation) << 8 | 4) {
            return Err(Failure::Authority);
        }
        let stack = self.stack.as_mut().ok_or(Failure::Authority)?;
        self.text.destroy();
        stack.destroy();
        pool.state = State::Revoked;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fault;
    fn image() -> Fabric {
        Fabric::sealed_code(&[0; 8]).unwrap()
    }

    #[test]
    fn phase_matrix_and_exhaustion() {
        // Check every command in every reachable phase. No invalid
        // request may change the banks, state or allocation high water.
        for (phase, allowed) in [
            (0, vec![1]),
            (1, vec![2, 4]),
            (2, vec![3, 4]),
            (3, vec![4]),
            (4, vec![5]),
        ] {
            for op in 0..=6 {
                let mut p = Pool::new();
                for n in 1..=phase {
                    p.command(256 + n, &image()).unwrap();
                }
                let before = (p.state, p.generation, p.banks.clone());
                let ok = p.command(256 + op, &image()).is_ok();
                assert_eq!(ok, allowed.contains(&op), "{phase} {op}");
                if !ok {
                    assert_eq!((p.state, p.generation, p.banks), before);
                }
            }
        }
        let mut p = Pool::new();
        p.generation = u32::MAX;
        let id = u64::from(u32::MAX) << 8;
        for op in [1, 4] {
            p.command(id + op, &image()).unwrap();
        }
        assert!(p.command(id + 5, &image()).is_err());
        assert_eq!((p.generation, p.state), (u32::MAX, State::Revoked));
    }

    #[test]
    fn pinned_release_and_delayed_completion() {
        for port in [Port::Cpu, Port::Dma] {
            let mut p = Pool::new();
            p.command(257, &image()).unwrap();
            let old = p
                .banks
                .as_mut()
                .unwrap()
                .1
                .issue(port, 1, Access::Write, 0, 8)
                .unwrap();
            assert!(p.command(258, &image()).is_err());
            p.command(260, &image()).unwrap();
            let before = p.banks.clone();
            assert!(p.command(261, &image()).is_err());
            assert_eq!(before, p.banks);
            assert!(p.command(513, &image()).is_err());
            assert_eq!(
                p.banks.as_mut().unwrap().1.finish(old, None),
                Err(Fault::Stale)
            );
            p.command(261, &image()).unwrap();
            assert!(p.command(257, &image()).is_err());
            p.command(513, &image()).unwrap();
            let stack = &mut p.banks.as_mut().unwrap().1;
            assert_eq!(stack.issue(port, 1, Access::Write, 0, 8), Err(Fault::Stale));
            let fresh = stack.issue(port, 2, Access::Write, 0, 8).unwrap();
            assert!(fresh.number() > old.number());
            stack.prepare(fresh).unwrap();
            assert_eq!(stack.finish(old, Some(&[7; 8])), Err(Fault::Stale));
            stack.finish(fresh, Some(&[9; 8])).unwrap();
            assert_eq!(stack.images()[0].data[..8], [9; 8]);
        }
    }

    #[test]
    fn no_write_execute_alias() {
        let mut p = Pool::new();
        p.command(257, &image()).unwrap();
        let (code, stack) = p.banks.as_ref().unwrap();
        assert!(code.preflight(Port::Cpu, 1, Access::Fetch, 0, 4).is_err());
        assert!(code.preflight(Port::Cpu, 1, Access::Write, 0, 4).is_ok());
        assert!(stack.preflight(Port::Cpu, 1, Access::Fetch, 0, 4).is_err());
        p.command(258, &image()).unwrap();
        assert!(p.take().is_err());
        p.command(259, &image()).unwrap();
        let (code, stack) = p.take().unwrap();
        for port in [Port::Cpu, Port::Dma] {
            assert!(code.preflight(port, 1, Access::Write, 0, 4).is_err());
        }
        assert!(code.preflight(Port::Cpu, 1, Access::Fetch, 0, 4).is_ok());
        assert!(stack.preflight(Port::Cpu, 1, Access::Write, 0, 8).is_ok());
        assert!(p.take().is_err());
    }
}
