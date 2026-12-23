//! FM16.05 bounded controller pipeline. A queued or dispatched command
//! has no Fabric effect. Commit atomically records its status alongside
//! any change to retained state. A lost status never undoes that change.
use super::{Command, Execution, Fault, Key, Machine, Stop, Worker};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Token {
    worker: Worker,
    sequence: u64,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Request {
    token: Token,
    key: Key,
    command: Command,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Disposition {
    Cancelled(Token),
    Completed(Token, Result<(), Fault>),
}

#[derive(Debug, PartialEq, Eq, Default)]
pub(super) struct Pipeline {
    last: u64,
    queued: Option<Request>,
    executing: Option<Request>,
    completed: Option<(Token, Result<(), Fault>)>,
}

impl Pipeline {
    pub(super) fn require_empty(&self) -> Result<(), Fault> {
        if self.queued.is_some() || self.executing.is_some() || self.completed.is_some() {
            return Err(Fault::Busy);
        }
        Ok(())
    }
}

impl Machine {
    /// Acceptance reserves a queue slot. Applicability is determined at
    /// commit, since a policy event or an earlier command may intervene.
    pub fn enqueue(&mut self, w: Worker, key: Key, command: Command) -> Result<Token, Fault> {
        self.authorize(w)?;
        self.current(key)?;
        if self.pipeline.queued.is_some() {
            return Err(Fault::Busy);
        }
        let sequence = self.pipeline.last.checked_add(1).ok_or(Fault::Exhausted)?;
        self.pipeline.last = sequence;
        let token = Token {
            worker: w,
            sequence,
        };
        self.pipeline.queued = Some(Request {
            token,
            key,
            command,
        });
        Ok(token)
    }

    pub fn dispatch(&mut self, t: Token) -> Result<(), Fault> {
        self.authorize(t.worker)?;
        let p = &mut self.pipeline;
        if p.executing.is_some() {
            return Err(Fault::Busy);
        }
        let request = p.queued.filter(|r| r.token == t).ok_or(Fault::Stale)?;
        p.queued = None;
        p.executing = Some(request);
        Ok(())
    }

    /// Reserve response capacity before changing Fabric. Ok here means
    /// a status was recorded. Retire returns the actual command status.
    pub fn commit(&mut self, t: Token) -> Result<(), Fault> {
        self.authorize(t.worker)?;
        if self.pipeline.completed.is_some() {
            return Err(Fault::Busy);
        }
        let request = self
            .pipeline
            .executing
            .filter(|r| r.token == t)
            .ok_or(Fault::Stale)?;
        let result = self.apply(request.key, request.command);
        self.pipeline.executing = None;
        self.pipeline.completed = Some((t, result));
        Ok(())
    }

    pub fn retire(&mut self, t: Token) -> Result<Disposition, Fault> {
        self.authorize(t.worker)?;
        let (_, result) = self
            .pipeline
            .completed
            .filter(|(token, _)| *token == t)
            .ok_or(Fault::Stale)?;
        self.pipeline.completed = None;
        Ok(Disposition::Completed(t, result))
    }

    /// The supervisor can empty a stopped executor without scheduling
    /// that worker or waiting for its endpoints. Visit oldest first.
    /// This is the command response, distinct from the migration result
    /// retained for delivery and acknowledgement by the next worker.
    pub fn drain_executor(&mut self, stop: Stop) -> Result<Disposition, Fault> {
        if stop.0 != self.worker {
            return Err(Fault::Stale);
        }
        if self.execution != Execution::Suspended {
            return Err(Fault::Phase);
        }
        let p = &mut self.pipeline;
        if let Some((token, status)) = p.completed.take() {
            return Ok(Disposition::Completed(token, status));
        }
        if let Some(request) = p.executing.take() {
            return Ok(Disposition::Cancelled(request.token));
        }
        if let Some(request) = p.queued.take() {
            return Ok(Disposition::Cancelled(request.token));
        }
        Err(Fault::Phase)
    }
}

#[test]
fn exhausted_queue_ticket_does_not_wrap() {
    let (mut m, w) = Machine::new(16, 102);
    let key = m.close(w).unwrap();
    m.pipeline.last = u64::MAX;
    assert_eq!(m.enqueue(w, key, Command::Begin), Err(Fault::Exhausted));
    assert_eq!(m.pipeline.require_empty(), Ok(()));
}
