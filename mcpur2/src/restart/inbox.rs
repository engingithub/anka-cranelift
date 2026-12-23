//! FM16.06. A retained hardware FIFO independent of the worker pipeline.
//! A successful offer transfers responsibility to the machine. On Busy
//! the producer retains this event and retries it before sending a later
//! event from the same ordered stream.
use super::{Evidence, Execution, Fault, Gate, Key, Machine, Port, Posted};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Final(Port, Posted),
    Signal(Key, Evidence),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acceptance {
    Applied,
    Buffered,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Inbox([Option<Event>; 2]);

impl Machine {
    pub fn buffered(&self) -> usize {
        self.inbox.0.iter().flatten().count()
    }

    fn apply_event(&mut self, event: Event) -> Result<(), Fault> {
        match event {
            Event::Final(p, t) => self.apply_final(p, t),
            Event::Signal(key, e) => self.apply_evidence(key, e),
        }
    }

    /// Check the projected endpoint state, including the earlier entry.
    /// No worker or endpoint action can change the binding while stopped.
    /// Destruction may revoke access but must preserve admitted debt.
    fn validate_offer(&self, event: Event) -> Result<(), Fault> {
        let earlier = self.inbox.0[0];
        if earlier == Some(event) {
            return Err(Fault::Stale);
        }
        match event {
            Event::Final(port, posted) => {
                if posted.0 != self.worker.machine || self.fabric.ticket(port) != Some(posted.1) {
                    return Err(Fault::Stale);
                }
            }
            Event::Signal(key, signal) => {
                self.check_key(key)?;
                match (self.fabric.gate, signal) {
                    (
                        Gate::Copy { prefix, .. },
                        signal @ (Evidence::Progress(_) | Evidence::CopyFence(_)),
                    ) => {
                        let previous = match earlier {
                            Some(Event::Signal(_, Evidence::Progress(n))) => n,
                            Some(Event::Signal(_, Evidence::CopyFence(_))) => {
                                return Err(Fault::Phase)
                            }
                            _ => prefix,
                        };
                        if let Evidence::Progress(end) = signal {
                            if end <= previous || end > self.fabric.images()[0].data.len() {
                                return Err(Fault::Range);
                            }
                        }
                    }
                    (
                        Gate::Published(_, acks) | Gate::Forward(_, acks),
                        Evidence::Invalidate(port),
                    ) => {
                        if acks[port as usize] {
                            return Err(Fault::Phase);
                        }
                    }
                    _ => return Err(Fault::Phase),
                }
            }
        }
        Ok(())
    }

    /// Trusted endpoint ingress. No new traffic can bypass the FIFO
    /// between a resume and the last retained effect.
    pub fn arrive(&mut self, event: Event) -> Result<Acceptance, Fault> {
        if self.execution == Execution::Running {
            self.running()?;
            self.apply_event(event)?;
            return Ok(Acceptance::Applied);
        }
        let n = self.buffered();
        if n == self.inbox.0.len() {
            return Err(Fault::Busy);
        }
        self.validate_offer(event)?;
        self.inbox.0[n] = Some(event);
        Ok(Acceptance::Buffered)
    }

    /// Replay is a machine action, independent of the old worker. Apply
    /// and remove the head in one exclusive step. A failed check leaves
    /// the entry intact for containment, never silently dropping work.
    pub fn replay_next(&mut self) -> Result<Event, Fault> {
        self.executing()?;
        let head = self.inbox.0[0].ok_or(Fault::Phase)?;
        self.apply_event(head)?;
        self.inbox.0[0] = self.inbox.0[1].take();
        Ok(head)
    }
}
