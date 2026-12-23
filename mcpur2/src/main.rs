use mcpur2::{
    boot::{
        entry::{
            block,
            rom::{Error, Rom, MAX_ROM},
            DevelopmentBoard, Phase, Rx, Trace,
        },
        Board,
    },
    cpu::{Cpu, Stop, SMOKE},
    Fabric,
};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    process::ExitCode,
};

const USAGE: &str =
    "Usage: mcpur2 [--supervisor | --rom [--console [--stdin]] [--dev-board | --fabric-board | --schedule-board | --kernel-board | --disk FILE | --admit FILE | --ba155 FILE]] [--budget N] [image.bin]\nRuns the built-in smoke image when no file is given.";

fn run() -> Result<ExitCode, String> {
    let mut args = env::args_os().skip(1);
    let mut budget = Fabric::MAX_IMAGE / 4;
    let mut path = None;
    let mut supervisor = false;
    let mut rom = false;
    let mut console = false;
    let mut stdin = false;
    let mut dev_board = false;
    let mut disk = None;
    let mut admit = false;
    let mut byte = false;
    let mut kernel_board = false;
    let mut schedule_board = false;
    let mut fabric_board = false;
    while let Some(arg) = args.next() {
        if arg == "--help" {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        if (arg == "--disk" || arg == "--admit" || arg == "--ba155") && disk.is_none() {
            byte = arg == "--ba155";
            admit = byte || arg == "--admit";
            disk = Some(args.next().ok_or(USAGE)?);
        } else if arg == "--kernel-board" {
            kernel_board = true;
        } else if arg == "--schedule-board" {
            schedule_board = true;
        } else if arg == "--fabric-board" {
            fabric_board = true;
        } else if arg == "--dev-board" {
            dev_board = true;
        } else if arg == "--stdin" && !stdin {
            stdin = true;
        } else if arg == "--console" {
            console = true;
        } else if arg == "--rom" {
            rom = true;
        } else if arg == "--supervisor" {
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
    if (stdin && !console)
        || (disk.is_some() && (kernel_board || schedule_board || fabric_board || dev_board || !rom))
        || (kernel_board && (schedule_board || fabric_board || dev_board || !rom))
        || (schedule_board && (dev_board || fabric_board || !rom))
        || (dev_board && fabric_board)
        || ((dev_board || fabric_board || console) && !rom)
        || (rom && (supervisor || path.is_none()))
    {
        return Err(USAGE.to_owned());
    }
    let limit = if admit {
        176 + 131072 + 16 + if byte { 7168 } else { 3072 }
    } else if rom {
        MAX_ROM
    } else {
        Fabric::MAX_IMAGE
    };
    let mut bytes = Vec::new();
    if let Some(path) = path {
        File::open(path)
            .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
    } else {
        bytes.extend_from_slice(&SMOKE);
    }
    if rom {
        let image = if byte {
            DevelopmentBoard::byte_access().reset(&bytes)
        } else if admit {
            DevelopmentBoard::admission().reset(&bytes)
        } else if disk.is_some() {
            DevelopmentBoard::storage().reset(&bytes)
        } else if kernel_board {
            DevelopmentBoard::kernel().reset(&bytes)
        } else if schedule_board {
            DevelopmentBoard::schedule().reset(&bytes)
        } else if fabric_board {
            DevelopmentBoard {
                devices: 31,
                ..Default::default()
            }
            .reset(&bytes)
        } else if dev_board {
            DevelopmentBoard::default().reset(&bytes)
        } else {
            Rom::reset(&bytes)
        }
        .map_err(|e| format!("ROM rejected: {e:?}"))?;
        let mut media = disk.map(|p| open_disk(p, admit, byte)).transpose()?;
        return boot(
            image,
            budget,
            console,
            stdin,
            media.as_mut().map(|f| f as &mut dyn block::Media),
        );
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

fn show(out: &mut dyn Write, phase: Phase, t: Trace) -> io::Result<()> {
    let i = t.instruction;
    write!(
        out,
        "{phase:?} pc={:#x} physical={:#x} word={:#010x}",
        i.pc, i.address, i.word
    )?;
    if let Some((rd, value)) = i.write {
        write!(out, " R{rd}={value}")?;
    }
    if let Some((addr, value)) = t.store {
        write!(out, " [{addr:#x}]={value:#x}")?;
        if addr == 0x9048 {
            write!(out, " tx domain={}", t.domain)?;
        }
    }
    writeln!(out, " -> {:?}", t.after)
}

fn open_disk(path: std::ffi::OsString, readonly: bool, byte: bool) -> Result<File, String> {
    use std::fs::OpenOptions;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true);
    let f = if readonly {
        File::open(path).map_err(|e| e.to_string())?
    } else {
        match opts.clone().create_new(true).open(&path) {
            Ok(f) => {
                f.set_len(block::SIZE).map_err(|e| e.to_string())?;
                f
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                opts.open(&path).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let meta = f.metadata().map_err(|e| e.to_string())?;
    let size = if byte { 7168 } else { block::SIZE };
    if !meta.is_file() || meta.len() != size {
        return Err(format!("expected a dedicated {size}-byte disk"));
    }
    Ok(f)
}

fn boot(
    rom: Rom,
    budget: usize,
    console: bool,
    stdin: bool,
    media: Option<&mut dyn block::Media>,
) -> Result<ExitCode, String> {
    let mut out: Box<dyn Write> = if console {
        Box::new(io::stderr())
    } else {
        Box::new(io::stdout())
    };
    let mut tx: Box<dyn Write> = if console {
        Box::new(io::stdout())
    } else {
        Box::new(io::sink())
    };
    let mut status = Ok(());
    let mut sink = |byte| {
        if status.is_ok() {
            status = tx
                .write_all(&[byte])
                .and_then(|_| tx.flush())
                .map_err(|e| e.to_string());
        }
        status.is_ok()
    };
    let mut input_status = Ok(());
    let mut source = || {
        if !stdin {
            return Rx::Pending;
        }
        let mut byte = [0];
        loop {
            match io::stdin().read(&mut byte) {
                Ok(0) => return Rx::End,
                Ok(_) => return Rx::Byte(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Rx::Pending,
                Err(e) => {
                    input_status = Err(e.to_string());
                    return Rx::Error;
                }
            }
        }
    };
    let code =
        run_rom(rom, budget, &mut out, &mut sink, media, &mut source).map_err(|e| e.to_string())?;
    input_status?;
    status?;
    Ok(code)
}

fn run_rom(
    rom: Rom,
    budget: usize,
    out: &mut dyn Write,
    sink: &mut impl FnMut(u8) -> bool,
    media: Option<&mut dyn block::Media>,
    source: &mut impl FnMut() -> Rx,
) -> io::Result<ExitCode> {
    let mut retired = 0;
    let mut logged = Ok(());
    let launched = rom.enter_with_media(budget, media, &mut *sink, |t| {
        retired += 1;
        if logged.is_ok() {
            logged = show(out, Phase::Reset, t);
        }
    });
    logged?;
    let mut machine = match launched {
        Ok(machine) => machine,
        Err(Error::Budget) => return Ok(ExitCode::from(3)),
        Err(e) => {
            eprintln!("reset stopped: {e:?}");
            return Ok(ExitCode::FAILURE);
        }
    };
    for _ in retired..budget {
        match machine.deliver_pending() {
            Ok(Some(cause)) => {
                let (h, _) = machine.saved().expect("published interrupt");
                writeln!(
                    out,
                    "irq={cause:?} event={} slot={} resume={:#x}",
                    h.event,
                    machine.context_slot(),
                    h.return_pc
                )?;
            }
            Err(e) => {
                eprintln!("interrupt stopped: {e:?}");
                return Ok(ExitCode::FAILURE);
            }
            Ok(None) => {}
        }
        let slot = machine.context_slot();
        let before = machine.phase();
        match machine.step_with_rx(&mut *source) {
            Ok(t) => {
                machine.drain_tx(&mut *sink);
                show(out, before, t)?;
                if slot != machine.context_slot() {
                    writeln!(
                        out,
                        "switch={slot}->{} pc={:#x}",
                        machine.context_slot(),
                        machine.active().unwrap().0.pc
                    )?;
                }
                if t.after == Phase::Halted {
                    return Ok(ExitCode::SUCCESS);
                }
            }
            Err(e) => {
                eprintln!("execution stopped: {e:?}");
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::from(3))
}
