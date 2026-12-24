// The harness runs one test with the ordinary in-process MCPUR.
use std::{cell::RefCell, path::PathBuf};
thread_local! {
    static CASE: RefCell<String> = RefCell::default();
    static RECORD: RefCell<String> = RefCell::default();
}
pub fn begin(name: &str) {
    CASE.with(|c| *c.borrow_mut() = name.into());
    RECORD.with(|s| s.borrow_mut().clear());
}
pub fn case() -> String {
    CASE.with(|c| c.borrow().clone())
}
pub fn log(line: String) {
    use std::fmt::Write;
    RECORD.with(|s| writeln!(s.borrow_mut(), "{line}").unwrap());
}
pub fn save(name: &str, bytes: &[u8]) {
    let out = PathBuf::from(std::env::var_os("K4L_OUT").unwrap());
    std::fs::write(out.join(name), bytes).unwrap();
}
pub fn end() {
    RECORD.with(|s| save(&format!("{}.trace", case()), s.borrow().as_bytes()));
}
