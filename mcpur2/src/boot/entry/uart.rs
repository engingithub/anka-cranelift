//! ADR 0005. The sink can accept a byte or apply backpressure.
//! It cannot choose the byte, mutate CPU state or inject a device write.
use super::*;
use std::collections::VecDeque;

pub(super) const READY: u64 = 0x9040;
pub(super) const TX: u64 = 0x9048;
const DEPTH: usize = 4;

#[derive(Default)]
pub(super) struct Uart(VecDeque<u8>);

impl Uart {
    pub fn ready(&self) -> u64 {
        u64::from(self.0.len() < DEPTH)
    }

    pub fn send(&mut self, value: u64) -> Option<()> {
        if self.ready() == 0 {
            return None;
        }
        self.0.push_back(u8::try_from(value).ok()?);
        Some(())
    }

    pub fn drain(&mut self, sink: impl FnOnce(u8) -> bool) {
        if self.0.front().copied().is_some_and(sink) {
            self.0.pop_front();
        }
    }
}

impl Machine {
    /// Offer one pending byte after a successful step. False retains it.
    pub fn drain_tx(&mut self, sink: impl FnOnce(u8) -> bool) {
        self.uart.drain(sink);
    }
}
