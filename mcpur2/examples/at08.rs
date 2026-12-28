// cargo build --locked --release --example at08
use std::{env, fs, io::Write};
fn main() {
    let args: Vec<_> = env::args_os().collect();
    assert_eq!(args.len(), 3);
    let input = fs::read_to_string(&args[1]).unwrap();
    let mut out = fs::File::create_new(&args[2]).unwrap();
    for row in input.lines() {
        let [id, word, initial, input, extra]: [&str; 5] =
            row.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let trace = mcpur2::boot::entry::at08::run(
            u32::from_str_radix(word, 16).unwrap(),
            initial.parse().unwrap(),
            input.parse().unwrap(),
            extra.parse().unwrap(),
        )
        .unwrap();
        writeln!(out, "{id}\t{trace}").unwrap();
    }
}
