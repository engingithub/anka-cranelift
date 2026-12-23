use mcpur2::{
    boot::Board,
    cpu::{Cpu, Stop, SMOKE},
    Fabric,
};
use std::{env, fs::File, io::Read, process::ExitCode};

const USAGE: &str =
    "Usage: mcpur2 [--supervisor] [--budget N] [image.bin]\nRuns the built-in smoke image when no file is given.";

fn run() -> Result<ExitCode, String> {
    let mut args = env::args_os().skip(1);
    let mut budget = Fabric::MAX_IMAGE / 4;
    let mut path = None;
    let mut supervisor = false;
    while let Some(arg) = args.next() {
        if arg == "--help" {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        if arg == "--supervisor" {
            supervisor = true;
        } else if arg == "--budget" {
            budget = args
                .next()
                .and_then(|v| v.to_str()?.parse().ok())
                .ok_or(USAGE)?;
        } else if path.is_none() && !arg.to_string_lossy().starts_with('-') {
            path = Some(arg);
        } else {
            return Err(USAGE.to_owned());
        }
    }
    let mut bytes = Vec::new();
    if let Some(path) = path {
        File::open(path)
            .and_then(|file| {
                file.take(Fabric::MAX_IMAGE as u64 + 1)
                    .read_to_end(&mut bytes)
            })
            .map_err(|e| e.to_string())?;
    } else {
        bytes.extend_from_slice(&SMOKE);
    }
    let (report, pc, r0, f) = if supervisor {
        let board = Board::provision(&bytes, 1).map_err(|err| format!("provision: {err:?}"))?;
        let d = board.descriptor();
        let mut machine = board.reset(d).map_err(|err| format!("reset: {err:?}"))?;
        println!(
            "reset=Supervisor pc={:#x} sp={:#x} vector={:#x} interrupts={} slots={}",
            machine.cpu().pc,
            machine.cpu().registers[mcpur2::boot::SP],
            d.trap_pc,
            machine.interrupts_enabled(),
            d.event_slots
        );
        let report = machine.run(budget);
        let cpu = machine.cpu();
        (report, cpu.pc, cpu.registers[0], cpu.flags)
    } else {
        let mut fabric = Fabric::sealed_code(&bytes)
            .map_err(|_| format!("expected 1..={} image bytes", Fabric::MAX_IMAGE))?;
        let mut cpu = Cpu::new(0, fabric.generation());
        let report = cpu.run(&mut fabric, budget);
        (report, cpu.pc, cpu.registers[0], cpu.flags)
    };
    for step in &report.steps {
        print!(
            "fetch={} pc={:#06x} physical={:#06x} word={:#010x}",
            step.ticket, step.pc, step.address, step.word
        );
        if let Some((rd, value)) = step.write {
            print!(" R{rd}={value}");
        }
        println!();
    }

    println!(
        "stop={:?} steps={} PC={} R0={} Z={} N={} C={} V={}",
        report.stop,
        report.steps.len(),
        pc,
        r0,
        f.z as u8,
        f.n as u8,
        f.c as u8,
        f.v as u8
    );
    Ok(match report.stop {
        Stop::Halted => ExitCode::SUCCESS,
        Stop::BudgetExhausted => ExitCode::from(3),
        _ => ExitCode::FAILURE,
    })
}

fn main() -> ExitCode {
    run().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        ExitCode::from(2)
    })
}
