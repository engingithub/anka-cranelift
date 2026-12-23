//! ADR 0011. Reset supervisor programmed I/O. No DMA and no knowledge
//! of guest directories, installation state, generations or executable files.
use super::rom::Error;
use std::io::{self, Read, Seek, SeekFrom, Write};

pub const SECTOR: usize = 512;
pub const SECTORS: u64 = 6;
pub const SIZE: u64 = SECTORS * SECTOR as u64;
const CAPACITY: u64 = 0x9dd0;
const COMMAND: u64 = 0x9dd8;
const STATUS: u64 = 0x9de0;
const BUFFER: u64 = 0x9e00;

/// A successful full write is durable before the next command. Short
/// writes may change a prefix. Media cannot supply guest RAM addresses.
pub trait Media {
    fn sectors(&self) -> u64;
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> io::Result<usize>;
    fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> io::Result<usize>;
}

impl Media for std::fs::File {
    fn sectors(&self) -> u64 {
        self.metadata().map_or(0, |m| m.len() / SECTOR as u64)
    }
    fn read_sector(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> io::Result<usize> {
        self.seek(SeekFrom::Start(offset(lba)?))?;
        self.read(out)
    }
    fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> io::Result<usize> {
        self.seek(SeekFrom::Start(offset(lba)?))?;
        let count = self.write(data)?;
        self.sync_data()?;
        Ok(count)
    }
}
fn offset(lba: u64) -> io::Result<u64> {
    lba.checked_mul(SECTOR as u64)
        .ok_or(io::ErrorKind::InvalidInput.into())
}

pub(super) struct Controller<'a> {
    media: &'a mut dyn Media,
    data: [u8; SECTOR],
    status: u64,
}

impl<'a> Controller<'a> {
    pub fn new(media: &'a mut dyn Media) -> Self {
        Self {
            media,
            data: [0; SECTOR],
            status: u64::MAX,
        }
    }
    pub fn contains(addr: u64) -> bool {
        (CAPACITY..BUFFER + SECTOR as u64).contains(&addr)
    }
    fn word(&mut self, addr: u64) -> Result<&mut [u8], Error> {
        let at = addr
            .checked_sub(BUFFER)
            .filter(|n| n % 8 == 0 && *n < SECTOR as u64)
            .ok_or(Error::Device)? as usize;
        Ok(&mut self.data[at..at + 8])
    }
    pub fn read(&mut self, addr: u64) -> Result<u64, Error> {
        match addr {
            CAPACITY => Ok(self.media.sectors()),
            STATUS => Ok(self.status),
            _ => Ok(u64::from_le_bytes(self.word(addr)?.try_into().unwrap())),
        }
    }
    pub fn write(&mut self, addr: u64, value: u64) -> Result<(), Error> {
        if addr != COMMAND {
            self.word(addr)?.copy_from_slice(&value.to_le_bytes());
            return Ok(());
        }
        let lba = value >> 1;
        let read = value & 1 == 0;
        self.status = u64::MAX;
        if read {
            self.data.fill(0);
        }
        if lba >= self.media.sectors() {
            return Ok(());
        }
        let result = if read {
            self.media.read_sector(lba, &mut self.data)
        } else {
            self.media.write_sector(lba, &self.data)
        };
        if let Ok(n @ 0..=SECTOR) = result {
            self.status = n as u64;
        }
        if read && self.status != SECTOR as u64 {
            self.data.fill(0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Probe {
        calls: u32,
    }
    impl Media for Probe {
        fn sectors(&self) -> u64 {
            1
        }
        fn read_sector(&mut self, _: u64, out: &mut [u8; SECTOR]) -> io::Result<usize> {
            self.calls += 1;
            out[..4].fill(0xff);
            Ok(4)
        }
        fn write_sector(&mut self, _: u64, _: &[u8; SECTOR]) -> io::Result<usize> {
            panic!("out-of-range write reached medium");
        }
    }

    #[test]
    fn bounded_words_and_short_read_scrub() {
        let mut p = Probe { calls: 0 };
        let mut ctrl = Controller::new(&mut p);
        for a in [
            CAPACITY + 1,
            STATUS,
            BUFFER - 8,
            BUFFER + 1,
            BUFFER + 505,
            BUFFER + 512,
            u64::MAX,
        ] {
            assert_eq!(ctrl.write(a, 1), Err(Error::Device));
        }
        assert_eq!(ctrl.read(COMMAND), Err(Error::Device));
        ctrl.write(BUFFER, 123).unwrap();
        ctrl.write(BUFFER + 504, 456).unwrap();
        assert_eq!(ctrl.read(BUFFER + 504), Ok(456));
        ctrl.write(COMMAND, 0).unwrap();
        assert_eq!(ctrl.read(STATUS), Ok(4));
        assert_eq!(ctrl.read(BUFFER), Ok(0));
        assert_eq!(ctrl.read(BUFFER + 504), Ok(0));
        for command in [2, 3, u64::MAX] {
            ctrl.write(COMMAND, command).unwrap();
            assert_eq!(ctrl.read(STATUS), Ok(u64::MAX));
        }
        assert_eq!(p.calls, 1);
    }
}
