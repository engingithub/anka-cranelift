//! The host provisions the two images. Only the guest writes the result.
use mcpur2::{
    boot::{
        entry::{Failure, Phase, ReturnPolicy},
        Board, SP,
    },
    cpu::Flags,
};

fn image(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn main() {
    // User: MOVI R0,17 / TRAP 7 / ADDI R0,R0,2 / HALT.
    // Kernel: ST SP,SP,-8 / MOVI R0,40 / ERET.
    let user = image(&[0x58000011, 0xe4000007, 0x40000002, 0xf8000000]);
    let kernel = image(&[0x87fffff8, 0x58000028, 0xe8000000]);
    for (name, len) in [("complete", 16), ("truncated", 10)] {
        let board = Board::provision(&kernel, 1).unwrap();
        let d = board.descriptor();
        let mut regs = [0; 16];
        regs[SP] = 0x2000;
        let policy = ReturnPolicy {
            trap: 7,
            lanes: 1,
            start_masked: false,
        };
        let mut m = board
            .launch_with_policy(d, &user[..len], regs, Flags::default(), true, policy)
            .unwrap();
        println!("[{name}]");
        for _ in 0..4 {
            let t = m.step().unwrap();
            println!(
                "pc={} physical={:#x} word={:#010x} -> {:?}",
                t.instruction.pc, t.instruction.address, t.instruction.word, t.after
            );
        }
        m.post_timer();
        let (header, saved) = m.saved().unwrap();
        println!(
            "event={} caller_pc={} return_pc={} saved_r0={}",
            header.event, saved.pc, header.return_pc, saved.registers[0]
        );
        if len == 16 {
            let t = m.step().unwrap();
            assert_eq!(t.after, Phase::User);
            assert!(m.saved().is_none());
            let (cpu, enabled) = m.active().unwrap();
            assert_eq!(
                (cpu.pc, cpu.registers[0], cpu.registers[SP]),
                (8, 40, 0x2000)
            );
            assert!(enabled && m.timer_pending());
            println!(
                "ERET -> User pc={} r0={} sp={:#x} event=consumed timer=pending",
                cpu.pc, cpu.registers[0], cpu.registers[SP]
            );
            let add = m.step().unwrap();
            assert_eq!(add.instruction.write, Some((0, 42)));
            let halt = m.step().unwrap();
            assert_eq!(halt.after, Phase::Halted);
            println!(
                "resumed_fetch={:#x} r0=42 stop=Halted",
                add.instruction.address
            );
        } else {
            assert_eq!(m.step(), Err(Failure::Destination));
            assert!(m.active().is_none() && m.timer_pending());
            assert_eq!(m.saved().unwrap().1.registers[0], 17);
            println!("ERET -> {:?} event=retained timer=pending", m.phase());
        }
    }
}
