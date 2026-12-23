//! Run the same guest TRAP with two handlers. All words are little endian.
use mcpur2::{
    boot::{
        entry::{Failure, Phase},
        Board, SP,
    },
    cpu::Flags,
};

fn main() {
    // TRAP 42, HALT. The continuation must never execute during entry.
    let user = [42, 0, 0, 0xe4, 0, 0, 0, 0xf8];
    for (name, store) in [("private", 0x87fffff8u32), ("outside", 0x87fc0000)] {
        // HALT at reset, then ST SP,SP,-8 or ST SP,SP,0 at the vector.
        let code = [0xf8000000, store, 0xf8000000]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let board = Board::provision(&code, 1).unwrap();
        let mut d = board.descriptor();
        d.trap_pc = 4;
        let mut regs = [0; 16];
        regs[SP] = 0x2000;
        let mut m = board
            .launch(d, &user, regs, Flags::default(), true)
            .unwrap();
        let before = m.user_stack().unwrap().to_vec();
        let trap = m.step().unwrap();
        let (header, saved) = m.saved().unwrap();
        println!(
            "[{name}] TRAP {} pc={} return={} user_sp={:#x} vector={} kernel_sp={:#x}",
            header.cause.code(),
            saved.pc,
            header.return_pc,
            saved.registers[SP],
            header.handler.trap_pc,
            m.active().unwrap().0.registers[SP]
        );
        assert_eq!(trap.after, Phase::Vector);
        m.post_timer();
        let result = m.step();
        if name == "private" {
            let step = result.unwrap();
            assert_eq!(step.store, Some((0x3ff8, 0x4000)));
            assert_eq!(step.after, Phase::Service);
            assert_eq!(&m.kernel_stack()[4088..], &0x4000u64.to_le_bytes());
            println!(
                "ST word={:#010x} physical={:#x} value={:#x}",
                step.instruction.word,
                step.store.unwrap().0,
                step.store.unwrap().1
            );
        } else {
            assert_eq!(result, Err(Failure::Stack));
            assert!(m.active().is_none() && m.kernel_stack().iter().all(|v| *v == 0));
        }
        assert_eq!(m.user_stack().unwrap(), before);
        assert_eq!(m.saved().unwrap().1.registers, regs);
        assert!(m.timer_pending());
        println!(
            "phase={:?} caller=preserved user_stack=unchanged timer=pending",
            m.phase()
        );
    }
}
