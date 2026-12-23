//! ADRs 0005 and 0012. The sink can accept a byte or apply backpressure.
//! It cannot choose the byte, mutate CPU state or inject a device write.
use super::*;
use std::collections::VecDeque;

pub(super) const READY: u64 = 0x9040;
pub(super) const TX: u64 = 0x9048;
pub(super) const RX: u64 = 0x9078;
/// A single transport observation, only requested on an authenticated LD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rx {
    Byte(u8),
    Pending,
    End,
    Error,
}
const DEPTH: usize = 4;

#[derive(Default)]
pub(super) struct Uart {
    tx: VecDeque<u8>,
    ended: bool,
}

impl Uart {
    pub fn receive(&mut self, source: impl FnOnce() -> Rx) -> Result<u64, Failure> {
        if self.ended {
            return Ok(257);
        }
        match source() {
            Rx::Byte(b) => Ok(b.into()),
            Rx::Pending => Ok(256),
            Rx::End => {
                self.ended = true;
                Ok(257)
            }
            Rx::Error => Err(Failure::Input),
        }
    }

    pub fn ready(&self) -> u64 {
        u64::from(self.tx.len() < DEPTH)
    }

    pub fn send(&mut self, value: u64) -> Option<()> {
        if self.ready() == 0 {
            return None;
        }
        self.tx.push_back(u8::try_from(value).ok()?);
        Some(())
    }

    pub fn drain(&mut self, sink: impl FnOnce(u8) -> bool) {
        if self.tx.front().copied().is_some_and(sink) {
            self.tx.pop_front();
        }
    }
}

impl Machine {
    /// Offer one pending byte after a successful step. False retains it.
    pub fn drain_tx(&mut self, sink: impl FnOnce(u8) -> bool) {
        self.uart.drain(sink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_octets_are_distinct_from_pending_and_sticky_eof() {
        let mut uart = Uart::default();
        for value in 0..=255u8 {
            assert_eq!(uart.receive(|| Rx::Byte(value)), Ok(value.into()));
        }
        assert_eq!(uart.receive(|| Rx::Pending), Ok(256));
        assert_eq!(uart.receive(|| Rx::End), Ok(257));
        assert_eq!(
            uart.receive(|| panic!("transport polled after EOF")),
            Ok(257)
        );
    }
}
