use mcpur2::boot::entry::{
    block::{Media, SECTOR, SIZE},
    rom::Error,
    DevelopmentBoard, Machine,
};
use std::io;
const INSTALL: &[u8] = include_bytes!("../evidence/storage-install.rom");
const UPGRADE: &[u8] = include_bytes!("../evidence/storage-upgrade.rom");
const VERIFY: &[u8] = include_bytes!("../evidence/storage-verify.rom");

#[derive(Clone)]
struct Disk {
    bytes: Vec<u8>,
    writes: Vec<u64>,
    reads: Vec<u64>,
    // Stop a selected read/write after a prefix, or report no space.
    read_limit: Option<(usize, usize)>,
    write_limit: Option<(usize, usize)>,
}
impl Default for Disk {
    fn default() -> Self {
        Self {
            bytes: vec![0; SIZE as usize],
            writes: vec![],
            reads: vec![],
            read_limit: None,
            write_limit: None,
        }
    }
}
impl Media for Disk {
    fn sectors(&self) -> u64 {
        (self.bytes.len() / SECTOR) as u64
    }
    fn read_sector(&mut self, lba: u64, data: &mut [u8; SECTOR]) -> io::Result<usize> {
        let n = self
            .read_limit
            .filter(|(i, _)| *i == self.reads.len())
            .map_or(SECTOR, |(_, n)| n);
        self.reads.push(lba);
        let i = lba as usize * SECTOR;
        data[..n].copy_from_slice(&self.bytes[i..i + n]);
        Ok(n)
    }
    fn write_sector(&mut self, lba: u64, data: &[u8; SECTOR]) -> io::Result<usize> {
        let n = self
            .write_limit
            .filter(|(i, _)| *i == self.writes.len())
            .map_or(SECTOR, |(_, n)| n);
        self.writes.push(lba);
        if n > SECTOR {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let i = lba as usize * SECTOR;
        self.bytes[i..i + n].copy_from_slice(&data[..n]);
        Ok(n)
    }
}

fn boot(rom: &[u8], disk: &mut Disk, budget: usize) -> Result<Machine, Error> {
    disk.writes.clear();
    disk.reads.clear();
    DevelopmentBoard::storage()
        .reset(rom)?
        .enter_with_media(budget, Some(disk), |_| true, |_| {})
}

fn installed() -> Disk {
    let mut disk = Disk::default();
    boot(INSTALL, &mut disk, 6000).unwrap();
    assert_eq!(disk.writes, [0, 1, 2]);
    disk
}

#[test]
fn versions_survive_reset_without_rewriting_files() {
    let mut disk = installed();
    let previous = disk.bytes.clone();
    assert!(previous.starts_with(b"int anka_sorder("));
    assert!(boot(VERIFY, &mut disk, 6000).is_err());
    boot(INSTALL, &mut disk, 6000).unwrap();
    assert!(disk.writes.is_empty());
    assert_eq!(disk.bytes, previous);
    boot(UPGRADE, &mut disk, 6000).unwrap();
    assert_eq!(disk.writes, [3, 4, 5]);
    assert_eq!(disk.bytes[..1536], previous[..1536]);
    assert!(disk.bytes[1536..].starts_with(b"int anka_sfold("));
    assert_eq!(disk.bytes, UPGRADE[UPGRADE.len() - SIZE as usize..]);
    boot(VERIFY, &mut disk, 6000).unwrap();
    assert_eq!(disk.reads, [5, 3, 4]);
    assert!(disk.writes.is_empty());
    boot(UPGRADE, &mut disk, 6000).unwrap();
    assert!(disk.writes.is_empty());
    assert!(boot(INSTALL, &mut disk, 6000).is_err());
    assert!(disk.writes.is_empty());
}

#[test]
fn no_implicit_device_or_bridge() {
    assert!(DevelopmentBoard::kernel().reset(INSTALL).is_err());
    assert!(DevelopmentBoard::storage()
        .reset(&INSTALL[..INSTALL.len() - 1])
        .is_err());
    let rom = DevelopmentBoard::storage().reset(INSTALL).unwrap();
    assert!(matches!(rom.enter(6000), Err(Error::Device)));
    let rom = DevelopmentBoard::kernel()
        .reset(include_bytes!("../evidence/integrated.rom"))
        .unwrap();
    assert!(matches!(
        rom.enter_with_media(6000, Some(&mut Disk::default()), |_| true, |_| {}),
        Err(Error::Device)
    ));
}

#[test]
fn changed_files_lengths_entries_and_markers_fail_closed() {
    let mut original = installed();
    boot(UPGRADE, &mut original, 6000).unwrap();
    for byte in [
        0, 81, 511, 512, 796, 1023, 1024, 1032, 1048, 1056, 1072, 1080, 1104, 1112, 1535,
    ] {
        let mut d = original.clone();
        d.bytes[1536 + byte] ^= 1;
        let snapshot = d.bytes.clone();
        assert!(
            matches!(boot(VERIFY, &mut d, 6000), Err(Error::Halted)),
            "{byte}"
        );
        assert_eq!(d.bytes, snapshot);
        assert!(d.writes.is_empty());
    }
}

#[test]
fn short_reads_and_full_media_do_not_publish() {
    let old = installed();
    let mut small = old.clone();
    small.bytes.truncate(5 * SECTOR);
    assert!(matches!(
        boot(UPGRADE, &mut small, 6000),
        Err(Error::Halted)
    ));
    assert!(small.writes.is_empty());
    for i in 0..9 {
        let mut d = old.clone();
        d.read_limit = Some((i, 511));
        assert!(
            matches!(boot(UPGRADE, &mut d, 6000), Err(Error::Halted)),
            "{i}"
        );
        d.read_limit = None;
        if d.writes.contains(&5) {
            boot(VERIFY, &mut d, 6000).unwrap();
        } else {
            boot(INSTALL, &mut d, 6000).unwrap();
        }
        assert!(d.writes.is_empty());
    }
    for i in 0..3 {
        for n in [0, 1, 8, 255, 504, 511, 513] {
            let mut d = old.clone();
            d.write_limit = Some((i, n));
            assert!(matches!(boot(UPGRADE, &mut d, 6000), Err(Error::Halted)));
            d.write_limit = None;
            assert_eq!(d.bytes[..1536], old.bytes[..1536]);
            assert!(boot(VERIFY, &mut d, 6000).is_err());
            boot(INSTALL, &mut d, 6000).unwrap();
            assert!(d.writes.is_empty());
            boot(UPGRADE, &mut d, 6000).unwrap();
            boot(VERIFY, &mut d, 6000).unwrap();
        }
    }
}

#[test]
fn reset_on_each_side_of_every_durable_write() {
    let old = installed();
    let mut complete = old.clone();
    let mut steps = 0;
    let mut writes = Vec::new();
    DevelopmentBoard::storage()
        .reset(UPGRADE)
        .unwrap()
        .enter_with_media(
            6000,
            Some(&mut complete),
            |_| true,
            |t| {
                steps += 1;
                if matches!(t.store,Some((0x9dd8,cmd)) if cmd&1!=0) {
                    writes.push(steps);
                }
            },
        )
        .unwrap();
    assert_eq!(writes.len(), 3);
    for (i, step) in writes.into_iter().enumerate() {
        for cut in [step - 1, step] {
            let mut disk = old.clone();
            assert!(matches!(boot(UPGRADE, &mut disk, cut), Err(Error::Budget)));
            let published = i == 2 && cut == step;
            assert_eq!(boot(VERIFY, &mut disk, 6000).is_ok(), published);
            if !published {
                boot(INSTALL, &mut disk, 6000).unwrap();
            }
            assert!(disk.writes.is_empty());
            boot(UPGRADE, &mut disk, 6000).unwrap();
            assert_eq!(disk.bytes, complete.bytes);
        }
    }
}
