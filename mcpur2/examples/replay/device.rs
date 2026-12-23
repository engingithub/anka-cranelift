//! One descriptor, one transaction and a consumable completion.
//! The injected frame or disk block is owned by the endpoint.
use mcpur2::{Access, Fabric, Fault, Port, Ticket};

pub enum Transfer {
    Rx(Vec<u8>),
    Tx(usize),
    Block(Vec<u8>),
}
enum Phase {
    Submit,
    Prepare(Ticket),
    Commit(Ticket),
    Done,
}

pub struct Device {
    request: Transfer,
    phase: Phase,
    completion: Option<Result<Vec<u8>, Fault>>,
}
impl Device {
    pub fn new(request: Transfer) -> Self {
        Self {
            request,
            phase: Phase::Submit,
            completion: None,
        }
    }
    pub fn take(&mut self) -> Option<Result<Vec<u8>, Fault>> {
        self.completion.take()
    }
    pub fn tick(&mut self, f: &mut Fabric) {
        let (kind, n, input) = match &self.request {
            Transfer::Rx(bytes) | Transfer::Block(bytes) => {
                (Access::Write, bytes.len(), Some(bytes.as_slice()))
            }
            Transfer::Tx(n) => (Access::Read, *n, None),
        };
        match self.phase {
            Phase::Submit => match f.issue(Port::Dma, 1, kind, 0, n) {
                Ok(t) => {
                    self.phase = Phase::Prepare(t);
                    return;
                }
                Err(e) => self.completion = Some(Err(e)),
            },
            Phase::Prepare(t) => match f.prepare(t) {
                Ok(_) => {
                    self.phase = Phase::Commit(t);
                    return;
                }
                Err(Fault::Stale) => self.completion = Some(f.finish(t, input)),
                Err(e) => panic!("unexpected phase failure: {e:?}"),
            },
            Phase::Commit(t) => self.completion = Some(f.finish(t, input)),
            Phase::Done => return,
        }
        self.phase = Phase::Done;
    }
}

#[test]
fn revoke_before_device_prepare_emits_no_frame() {
    let mut f = Fabric::new(512, false);
    let mut tx = Device::new(Transfer::Tx(512));
    tx.tick(&mut f);
    f.revoke();
    tx.tick(&mut f);
    assert_eq!(tx.take(), Some(Err(Fault::Stale)));
    tx.tick(&mut f);
    assert_eq!((tx.take(), f.ticket(Port::Dma)), (None, None));
}
