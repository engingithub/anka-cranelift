use super::*;
use crate::{Fault, Image, Stage, Ticket};
const ADD: u32 = 0xd901bfd7;
struct Rig {
    cancelling: bool,
    board: Board,
    b: Cpu,
    timer: Option<Machine>,
    dma: Fabric,
    other: Fabric,
    ticket: Option<Ticket>,
    epoch: u64,
}
impl Rig {
    fn new() -> Self {
        let code = Fabric::sealed_code(&ADD.to_le_bytes()).unwrap();
        let cpu = Cpu::new(0, code.generation());
        let board = Board {
            cpu: cpu.clone(),
            code,
            stack: user_stack(0),
            width: 8,
            grant: 11,
            rank: 0,
            writer: 0,
            writes: 0,
        };
        Self {
            cancelling: false,
            board,
            b: cpu,
            timer: None,
            dma: user_stack(0),
            other: user_stack(0),
            ticket: None,
            epoch: 0,
        }
    }
    fn begin(&mut self) -> u64 {
        for f in [&mut self.board.stack, &mut self.dma] {
            if self.epoch != 0 {
                f.recreate().unwrap();
                // Trusted board provisioning after release. Replace fixture markers.
                assert_eq!(f.stage, Stage::Fresh);
                f.images[0] = Image::clean(Fabric::MAX_IMAGE);
                f.stage = Stage::Granted;
            }
        }
        let b = &mut self.board;
        b.grant = 11;
        self.epoch += 1;
        b.cpu = Cpu::new(0, b.code.generation());
        b.cpu.frame = Some(Frame {
            owner: 1,
            generation: b.stack.generation(),
            parent_fp: 0,
            kinds: [None; 6],
            spill: [None; 2],
        });
        b.cpu
            .install(
                0,
                Pointer {
                    local: CELL,
                    position: 0,
                },
            )
            .unwrap();
        b.cpu.registers[SP] = 0x1fc0;
        b.cpu.registers[FP] = 0x1fc0;
        b.cpu.registers[6] = 1;
        b.write(0);
        b.rank += 1;
        self.b = b.cpu.clone();
        self.b.registers[6] = 2;
        let t = self
            .dma
            .issue(Port::Dma, self.dma.generation(), Access::Write, 0, 8)
            .unwrap();
        self.dma.prepare(t).unwrap();
        if let Some(old) = self.ticket {
            assert_eq!(self.dma.finish(old, Some(&[1; 8])), Err(Fault::Stale));
            assert_eq!(self.dma.ticket(Port::Dma), Some(t));
        }
        self.ticket = Some(t);
        self.epoch
    }
    fn pause(&mut self) {
        let board = crate::boot::Board::provision(
            &[0x87fffff8u32, 0xe8000000].map(u32::to_le_bytes).concat(),
            1,
        )
        .unwrap();
        let desc = board.descriptor();
        let mut timer = board
            .launch_with_policy(
                desc,
                &ADD.to_le_bytes(),
                self.board.cpu.registers,
                Flags::default(),
                true,
                ReturnPolicy::default(),
            )
            .unwrap();
        timer.user = self.board.cpu.clone();
        timer.post_timer();
        assert_eq!(timer.deliver_pending(), Ok(Some(Cause::Timer)));
        assert_eq!(timer.saved().unwrap().1, &self.board.cpu);
        self.timer = Some(timer);
    }
    fn resume(&mut self) {
        let mut timer = self.timer.take().unwrap();
        timer.step().unwrap();
        timer.step().unwrap();
        assert_eq!(timer.active(), Some((&self.board.cpu, true)));
        self.board.cpu = timer.user;
    }
    fn execute(&mut self, i: usize) -> Option<u64> {
        assert!(i == 1 || self.timer.is_none());
        let b = &mut self.board;
        if i == 1 {
            std::mem::swap(&mut b.cpu, &mut self.b)
        }
        let snap = (b.cpu.clone(), b.stack.images()[0].clone(), b.rank, b.writes);
        let result = match b.step() {
            Ok(()) => Some(b.cpu.registers[4]),
            Err("authority") => {
                assert_eq!(
                    snap,
                    (b.cpu.clone(), b.stack.images()[0].clone(), b.rank, b.writes)
                );
                None
            }
            Err(msg) => panic!("{msg}"),
        };
        if i == 1 {
            std::mem::swap(&mut b.cpu, &mut self.b)
        }
        result
    }
    fn other(&mut self, v: u64) {
        transfer(&mut self.other, 0, 8, Some(&v.to_le_bytes())).unwrap();
        assert_eq!(
            transfer(&mut self.other, 0, 8, None).unwrap(),
            v.to_le_bytes()
        );
    }
    fn value(&self) -> u64 {
        u64::from_le_bytes(
            self.board.stack.images()[0].data[BASE..BASE + 8]
                .try_into()
                .unwrap(),
        )
    }
    fn device(&self) -> u64 {
        u64::from_le_bytes(self.dma.images()[0].data[..8].try_into().unwrap())
    }
    fn revoke(&mut self, epoch: u64) {
        assert_eq!(epoch, self.epoch);
        self.board.grant = 0;
    }
    fn cancel(&mut self) {
        assert!(!self.cancelling);
        assert_eq!(self.dma.ticket(Port::Dma), self.ticket);
        self.cancelling = true;
    }
    fn finish(&mut self, complete: bool) {
        assert!(std::mem::take(&mut self.cancelling));
        if !complete {
            self.dma.destroy();
            assert_eq!(self.dma.release(), Err(Fault::Busy));
        }
        let result = self
            .dma
            .finish(self.ticket.unwrap(), Some(&77u64.to_le_bytes()));
        if complete {
            result.unwrap();
        } else {
            assert_eq!(result, Err(Fault::Stale));
        }
    }
    fn retire(&mut self, pending: u8) -> bool {
        if self.dma.ticket(Port::Dma).is_some() || pending != 0 {
            return false;
        }
        for f in [&mut self.board.stack, &mut self.dma] {
            f.destroy();
            f.release().unwrap();
            assert_eq!(f.images()[0], Image::clean(Fabric::MAX_IMAGE));
        }
        self.board.grant = 0;
        true
    }
    fn late(&mut self) {
        assert_eq!(
            self.dma.finish(self.ticket.unwrap(), Some(&[1; 8])),
            Err(Fault::Stale)
        );
    }
}
