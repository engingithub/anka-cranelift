//! FP07 batch interface. No expected PCs or results cross this boundary.
use mcpur2::boot::entry::Replay;
use std::io::{self, BufRead};

fn main() {
    let mut args = std::env::args().skip(1);
    let bytes = std::fs::read(args.next().unwrap()).unwrap();
    let size = args.next().unwrap().parse().unwrap();
    let mut board = Replay::load(&bytes, size).expect("invalid linked FP07 fixture");
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let values: Vec<_> = line
            .unwrap()
            .split_whitespace()
            .map(|x| u64::from_str_radix(x, 16).unwrap())
            .collect();
        let [pc, steps, path, a, b, c] = board
            .run(values.try_into().unwrap())
            .unwrap_or_else(|e| panic!("row {}: {e:?}", i + 1));
        println!("{pc:x} {steps:x} {path:x} {a:x} {b:x} {c:x}");
    }
}
