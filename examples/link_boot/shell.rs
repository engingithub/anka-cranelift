//! MCPUR2.19.01. Assemble and link a guest supervisor and a scalar user
//! shell. Neither command dispatch nor terminal policy lives in the emulator.
use super::*;
use anka::anka64::isa::{R3, R6};

fn say(a: &mut Asm64, s: &[u8]) {
    for &b in s {
        a.movi(R0, b.into());
        a.trap(7);
    }
}

// Resolve forward branches relative to the issuing instruction.
fn branch(a: &mut Asm64, cond: Cond) -> i32 {
    let pc = a.here();
    a.bcc(cond, 0);
    pc
}
fn bind(a: &mut Asm64, pc: i32) {
    let delta = a.here() - pc;
    assert!((1..(1 << 21)).contains(&delta));
    a.words_mut()[pc as usize] |= delta as u32;
}

fn driver() -> (Asm64, u64) {
    let mut k = Asm64::new();
    k.st(SP, SP, -8);
    k.movi(R1, 0x9020);
    k.ld(R2, R1, 0);
    k.cmpi(R2, 7);
    k.bcc(Cond::Eq, 2);
    k.halt();
    k.ld(R0, R1, 8); // saved request. 256 reads, 0..255 writes
    k.cmpi(R0, 256);
    let read = branch(&mut k, Cond::Eq);
    k.bcc(Cond::Ult, 2);
    k.halt();
    let ready = k.here();
    k.ld(R2, R1, 32);
    k.cmpi(R2, 0);
    k.bcc(Cond::Eq, ready - k.here());
    k.st(R0, R1, 40);
    k.eret();
    bind(&mut k, read);
    // Return pending as well as EOF. Never spin on RX with interrupts masked.
    k.ld(R0, R1, 88);
    k.eret();
    let reset = k.here() as u64 * 4;
    k.movi(R1, 0x9000);
    for (off, value) in [(0, 0x2000), (8, 7), (16, 0)] {
        k.movi(R2, value);
        k.st(R2, R1, off);
    }
    (k, reset)
}

fn program() -> Asm64 {
    let mut a = Asm64::new();
    // 64 scalar words in a private stack bank. R2 is the cursor, R3
    // the byte count. R6 tracks CR so only the LF of CRLF is swallowed.
    a.movi(R1, 0x1e00);
    a.movi(R6, 0);
    let prompt = a.here();
    say(&mut a, b"anka> ");
    a.mov(R2, R1);
    a.movi(R3, 0);
    let next = a.here();
    a.movi(R0, 256);
    a.trap(7);
    a.cmpi(R0, 256);
    a.bcc(Cond::Eq, next - a.here());
    a.cmpi(R0, 257);
    let eof = branch(&mut a, Cond::Eq);
    a.mov(R4, R6);
    a.movi(R6, 0);
    a.cmpi(R0, 10);
    let not_lf = branch(&mut a, Cond::Ne);
    a.cmpi(R4, 1);
    a.bcc(Cond::Eq, next - a.here());
    let lf = branch(&mut a, Cond::Al);
    bind(&mut a, not_lf);
    a.cmpi(R0, 13);
    let ordinary = branch(&mut a, Cond::Ne);
    a.movi(R6, 1);
    let cr = branch(&mut a, Cond::Al);
    bind(&mut a, ordinary);
    // A bad byte or overflow poisons the whole line. Never execute a
    // truncated prefix or let the remaining suffix become a new command.
    a.cmpi(R3, 64);
    let full = branch(&mut a, Cond::Uge);
    a.cmpi(R0, 32);
    let control = branch(&mut a, Cond::Ult);
    a.cmpi(R0, 126);
    let high = branch(&mut a, Cond::Ugt);
    a.st(R0, R2, 0);
    a.addi(R2, R2, 8);
    a.addi(R3, R3, 1);
    a.bcc(Cond::Al, next - a.here());
    for j in [full, control, high] {
        bind(&mut a, j);
    }
    a.movi(R3, 65);
    a.bcc(Cond::Al, next - a.here());
    for j in [lf, cr] {
        bind(&mut a, j);
    }
    a.cmpi(R3, 0);
    a.bcc(Cond::Eq, prompt - a.here());
    a.cmpi(R3, 64);
    let bad = branch(&mut a, Cond::Ugt);
    for command in ["help", "exit", "echo"] {
        let mut miss = vec![];
        a.cmpi(R3, 4);
        miss.push(branch(
            &mut a,
            if command == "echo" {
                Cond::Ult
            } else {
                Cond::Ne
            },
        ));
        for (i, b) in command.bytes().enumerate() {
            a.ld(R4, R1, i as i32 * 8);
            a.cmpi(R4, b.into());
            miss.push(branch(&mut a, Cond::Ne));
        }
        match command {
            "help" => say(&mut a, b"help echo exit\n"),
            "exit" => {
                a.movi(R0, 0);
                a.halt();
            }
            _ => {
                a.cmpi(R3, 4);
                let empty = branch(&mut a, Cond::Eq);
                a.ld(R4, R1, 32);
                a.cmpi(R4, 32);
                miss.push(branch(&mut a, Cond::Ne));
                a.addi(R5, R1, 40);
                let emit = a.here();
                a.cmp(R5, R2);
                let done = branch(&mut a, Cond::Eq);
                a.ld(R0, R5, 0);
                a.trap(7);
                a.addi(R5, R5, 8);
                a.bcc(Cond::Al, emit - a.here());
                bind(&mut a, empty);
                bind(&mut a, done);
                say(&mut a, b"\n");
            }
        }
        if command != "exit" {
            a.bcc(Cond::Al, prompt - a.here());
        }
        for j in miss {
            bind(&mut a, j);
        }
    }
    say(&mut a, b"unknown command\n");
    a.bcc(Cond::Al, prompt - a.here());
    bind(&mut a, bad);
    say(&mut a, b"invalid line\n");
    a.bcc(Cond::Al, prompt - a.here());
    bind(&mut a, eof);
    a.movi(R0, 0);
    a.halt();
    a
}

pub fn build(linker: &[u8]) -> Vec<u8> {
    let (kernel, reset) = driver();
    let k = run_ankald(linker, &[&object("vector", kernel)], "vector").unwrap();
    let u = run_ankald(linker, &[&object("shell", program())], "shell").unwrap();
    assert_eq!((k.entry, u.entry), (0, 0));
    let mut rom = b"MCP2ROM1".to_vec();
    words(&mut rom, &[k.code_size, reset, k.entry, u.code_size]);
    for module in [k, u] {
        rom.extend_from_slice(&module.bytes[..module.code_size as usize]);
    }
    rom
}
