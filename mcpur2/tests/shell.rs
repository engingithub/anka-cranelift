use mcpur2::boot::entry::{rom::Rom, Failure, Phase, Rx};
const ROM: &[u8] = include_bytes!("../evidence/shell.rom");

fn session(bytes: &[u8]) -> (String, usize) {
    let (_, mut machine) = Rom::reset(ROM).unwrap().enter(7).unwrap();
    let mut out = Vec::new();
    let mut consumed = 0;
    for _ in 0..50000 {
        let mut polled = false;
        let t = machine
            .step_with_rx(|| {
                polled = true;
                if let Some(b) = bytes.get(consumed) {
                    consumed += 1;
                    Rx::Byte(*b)
                } else {
                    Rx::End
                }
            })
            .unwrap();
        if polled {
            assert_eq!(t.domain, 1);
            assert_eq!(t.instruction.word, 0x80040058);
        }
        machine.drain_tx(|b| {
            out.push(b);
            true
        });
        if t.after == Phase::Halted {
            return (String::from_utf8(out).unwrap(), consumed);
        }
    }
    panic!("guest shell never halted");
}
#[test]
fn commands_and_multiple_line_endings() {
    let command = b"help\r\necho guest shell\nexit\r";
    let mut bytes = command.to_vec();
    bytes.extend_from_slice(b"echo not consumed\n");
    assert_eq!(
        session(&bytes),
        (
            "anka> help echo exit\nanka> guest shell\nanka> ".to_owned(),
            command.len()
        )
    );
    assert_eq!(
        session(b"help!\nexit now\nechox\necho\nexit\n").0,
        "anka> unknown command\nanka> unknown command\nanka> unknown command\nanka> \nanka> "
    );
}
#[test]
fn exact_limit_and_bad_lines_do_not_execute_a_prefix_or_suffix() {
    let arg = "a".repeat(59);
    let input = format!("echo {arg}\necho {arg}exit\necho bad\0exit\necho ok\nexit\n");
    assert_eq!(
        session(input.as_bytes()).0,
        format!("anka> {arg}\nanka> invalid line\nanka> invalid line\nanka> ok\nanka> ")
    );
    assert_eq!(session(b"\xff\nexit\n").0, "anka> invalid line\nanka> ");
}
#[test]
fn eof_never_executes_an_unterminated_line() {
    assert_eq!(session(b"echo partial").0, "anka> ");
    assert_eq!(session(b"\r\n\n").0, "anka> anka> anka> ");
}
#[test]
fn pending_is_retryable_and_transport_failure_is_terminal() {
    let (_, mut m) = Rom::reset(ROM).unwrap().enter(7).unwrap();
    let mut reads = 0;
    for _ in 0..400 {
        let t = m.step_with_rx(|| {
            reads += 1;
            if reads == 1 {
                Rx::Pending
            } else {
                Rx::Error
            }
        });
        m.drain_tx(|_| true);
        if let Err(e) = t {
            assert_eq!(e, Failure::Input);
            assert_eq!(reads, 2);
            assert_eq!(m.phase(), Phase::Quarantine(Failure::Input));
            assert_eq!(
                m.step_with_rx(|| panic!("retried input")).err(),
                Some(Failure::Input)
            );
            return;
        }
    }
    panic!("no error reported")
}
#[test]
fn user_load_and_wrong_direction_do_not_consume_transport() {
    for (at, word) in [
        (40 + 100, 0x80009078u32),
        (40 + 64, 0x84040058),
        (40 + 64, 0x80040059),
    ] {
        let mut rom = ROM.to_vec();
        rom[at..at + 4].copy_from_slice(&word.to_le_bytes());
        let (_, mut m) = Rom::reset(&rom).unwrap().enter(7).unwrap();
        for _ in 0..300 {
            let result = m.step_with_rx(|| panic!("invalid access polled transport"));
            m.drain_tx(|_| true);
            if result.is_err() {
                break;
            }
        }
        assert!(matches!(m.phase(), Phase::Quarantine(_)));
    }
}
