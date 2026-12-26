// Capture the actual inputs and retirement of the linked reference tests.
// No expected results or PC sequence are supplied to a replay machine.
struct Replay {
    rows: std::cell::RefCell<std::io::BufWriter<fs::File>>,
}
impl Replay {
    fn new(name: &str, image: &super::AnkaldLinkedImage) -> Self {
        let root = PathBuf::from(std::env::var_os("ANKA_RS03_DIR").unwrap()).join("fp07");
        fs::create_dir_all(&root).unwrap();
        assert_eq!(image.entry, 0);
        fs::write(root.join(format!("{name}.bin")), &image.bytes).unwrap();
        let file = fs::File::create(root.join(format!("{name}.tsv"))).unwrap();
        Self {
            rows: std::cell::RefCell::new(std::io::BufWriter::new(file)),
        }
    }
    fn record(&self, start: &[u64; 10], cpu: &Anka64Core, steps: u64, path: u64, words: usize) {
        use std::io::Write;
        let mut rows = self.rows.borrow_mut();
        for v in start {
            write!(rows, "{v:x} ").unwrap();
        }
        write!(rows, "{:x} {steps:x} {path:x}", cpu.pc).unwrap();
        for v in &cpu.r[..words] {
            write!(rows, " {v:x}").unwrap();
        }
        writeln!(rows).unwrap();
    }
}
