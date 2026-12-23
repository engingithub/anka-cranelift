//! Reset-only hardware. No AOM parsing, symbol resolution or guest calls here.
use super::{rom::Error, *};
use crate::Image;
pub(super) const BASE: u64 = 0x20000;
// BA155 uses a larger snapshot, followed by 3*AOM link scratch.
fn layout(a: &[u8]) -> (usize, usize) {
    if a.len() == 7168 {
        (8192, 20480)
    } else {
        (4096, 8192)
    }
}
pub(super) const SEAL: u64 = 0x9de8;
// Fixed banks have no migration port. Physical origins are independent of
// the supervisor's virtual code and control addresses.
fn fixed(size: usize, origin: usize, sealed: bool) -> Fabric {
    let mut f = Fabric::new(8, sealed);
    f.origin = origin;
    f.images = [Image::clean(size), Image::clean(0)];
    f.images[0].initialized.fill(true);
    f
}
// Fields are pinned by firmware. Disk bytes never set machine limits.
fn field(archive: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(archive[offset..offset + 8].try_into().unwrap())
}
const STACK: usize = 2664;
const DISPATCHES: usize = 2672;
const PLACEMENT: usize = 2696;
const LINKER_SIZE: usize = 2712;
pub(super) fn board(code: &[u8], epoch: u64, archive: &[u8]) -> Result<Board, Error> {
    let (output, top) = layout(archive);
    let start = field(archive, PLACEMENT);
    let size = field(archive, 2704);
    let stack = field(archive, STACK);
    let linker = field(archive, LINKER_SIZE);
    let ram = field(archive, 2680);
    let virtual_size = field(archive, 2688);
    // Low 64 KiB belongs to the ordinary board. The extension puts the
    // private workspace first and the immutable code at the next page.
    if start < 0x10000
        || !start.is_multiple_of(4096)
        || !(16..=65536).contains(&stack)
        || !stack.is_multiple_of(16)
        || !(8..code.len() as u64).contains(&linker)
        || !linker.is_multiple_of(4)
        || virtual_size < BASE + top as u64 + stack
        || field(archive, DISPATCHES) == 0
        || !(1..=(top - output) as u64).contains(&field(archive, 2656))
    {
        return Err(Error::Device);
    }
    let code_offset = (top as u64 + stack).next_multiple_of(4096);
    if start
        .checked_add(size)
        .is_none_or(|end| end > ram || usize::try_from(end).is_err())
        || size < code_offset + code.len() as u64
    {
        return Err(Error::Device);
    }
    let mut bank = fixed(code.len(), (start + code_offset) as usize, true);
    bank.images[0].store(0..code.len(), code);
    Ok(Board::with_code(bank, epoch))
}

pub(super) struct Workspace {
    ram: Fabric,
    output: usize,
    remaining: u64,
    linker_pc: u64,
}
impl Workspace {
    pub fn new(archive: &[u8], code_size: u64) -> Self {
        let stack = field(archive, STACK);
        let (output, top) = layout(archive);
        Self {
            output,
            ram: fixed(
                top + stack as usize,
                field(archive, PLACEMENT) as usize,
                false,
            ),
            remaining: field(archive, DISPATCHES),
            linker_pc: code_size - field(archive, LINKER_SIZE),
        }
    }
    pub fn charge(&mut self, pc: u64) -> Result<(), Error> {
        if pc >= self.linker_pc {
            self.remaining = self.remaining.checked_sub(1).ok_or(Error::Budget)?;
        }
        Ok(())
    }
    pub fn access(
        &mut self,
        cpu: &mut Cpu,
        step: &mut Step,
    ) -> Result<Option<(usize, u64)>, Error> {
        let a = common::address(cpu, step.word).ok_or(Error::Stack)?;
        // After entering the linker, only result fields, work counters,
        // scratch and its own stack are writable. Freeze the input snapshot.
        if cpu.pc >= self.linker_pc
            && matches!(step.word >> 26, 0x1f | 0x21)
            && a - BASE < self.output as u64
            && !matches!(a - BASE, 48..=87 | 128..=135)
        {
            return Err(Error::Device);
        }
        common::memory_word(cpu, &mut self.ram, BASE, step).map_err(|_| Error::Stack)
    }
    pub fn seal(self, n: u64) -> Result<Fabric, Error> {
        let byte = self.output == 8192;
        if n != if byte { 156 } else { 168 } || !ready(&self.ram) {
            return Err(Error::Device);
        }
        let ram = &self.ram.images[0].data;
        let image = &ram[self.output..];
        let mut code = Fabric::sealed_code(&image[..n as usize]).map_err(|_| Error::Device)?;
        if byte {
            if [56, 64, 72, 80].map(|i| field(ram, i)) != [156, 160, 0, 2088] {
                return Err(Error::Device);
            }
            code.byte_sites = Some(protected::byte::validate(&image[..2088])?);
        }
        code.origin = 0x5000;
        Ok(code)
    }
}
