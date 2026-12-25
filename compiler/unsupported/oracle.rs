// Appended only to the host reference executable.
fn main() {
    use io::{ErrorKind::*, Read, Write};
    let p = Path::new("anka-fallback-nonexistent");
    fn check<T>(r: io::Result<T>, kind: io::ErrorKind) {
        assert_eq!(r.err().unwrap().kind(), kind);
    }
    check(getcwd(), Unsupported);
    check(current_exe(), Unsupported);
    check(exists(p), Unsupported);
    check(unlink(p), Unsupported);
    check(lookup_host("example.invalid", 0), Unsupported);
    check(host::hostname(), Unsupported);
    check(output(&mut Command::new("unused")), Unsupported);
    check(pipe(), Unsupported);
    check(available_parallelism(), NotFound);
    assert_eq!(current_os_id(), None);
    assert_eq!(errno(), 0);
    assert!(!is_interrupted(4));
    yield_now();
    unsafe { cleanup() };
    for n in [0, 1, 4, 8] {
        let mut bytes = *b"Anka64!\n";
        assert_eq!(Stdin.read(&mut bytes[..n]).unwrap(), 0);
        assert_eq!(&bytes, b"Anka64!\n");
        assert_eq!(Stdout.write(&bytes[..n]).unwrap(), n);
    }
    Stdout.flush().unwrap();
    std::panic::set_hook(Box::new(|_| {}));
    assert!(std::panic::catch_unwind(Instant::now).is_err());
    assert!(std::panic::catch_unwind(|| sleep(Duration::ZERO)).is_err());
}
