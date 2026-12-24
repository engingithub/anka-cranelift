use mcpur2::boot::entry::{Failure, Linked};
const AOM: &[u8] = include_bytes!("../../docs/evidence/k2/encode_wait_result.aom");
const FIRST: &[u8] = include_bytes!("../../docs/evidence/k2/encoder-first.bin");
const SECOND: &[u8] = include_bytes!("../../docs/evidence/k2/caller-first.bin");

#[test]
fn saved_kernel_encoder() {
    assert_eq!(&FIRST[..140], &AOM[112..252]);
    // With the caller first ankald renumbers only the frame index.
    assert_eq!(&SECOND[56..60], &0xb0000001u32.to_le_bytes());
    assert_eq!(&SECOND[60..196], &AOM[116..252]);
    for (image, entry, leaf) in [(FIRST, 140, 0), (SECOND, 0, 56)] {
        let mut seen = [false; 35];
        for (d, payload, tag, detail) in [
            (0, 0, 0, 0),
            (0, 42, 0, 42),
            (0, 1 << 63, 0, 1 << 63),
            (0, u64::MAX, 0, u64::MAX),
            (1, 99, 1, 0),
            (2, 99, 2, 0),
            (3, 99, 3, 0),
            (4, 0, u64::MAX, 77),
            (1 << 32, 0, u64::MAX, 77),
            (u64::MAX, 0, u64::MAX, 77),
        ] {
            let mut m = Linked::load(&image[..196], &image[200..], entry, [d, payload]).unwrap();
            let mut pcs = vec![];
            for _ in 0..80 {
                if m.complete() {
                    break;
                }
                let pc = m.cpu().pc;
                let s = m.step().unwrap_or_else(|e| panic!("pc={pc} {e:?}"));
                assert_eq!(s.pc, pc);
                assert_eq!(s.word.to_le_bytes(), image[pc as usize..pc as usize + 4]);
                if (leaf..leaf + 140).contains(&pc) {
                    seen[((pc - leaf) / 4) as usize] = true;
                }
                pcs.push(pc);
            }
            assert!(m.complete());
            assert_eq!(pcs[9..11], [entry + 36, leaf]);
            assert_eq!(&pcs[pcs.len() - 3..], &[entry + 40, entry + 44, entry + 48]);
            assert_eq!(m.cpu().pc, entry + 52);
            assert_eq!(m.cpu().call_depth(), 0);
            assert_eq!(m.cpu().registers[15], 0x2000);
            assert_eq!(m.cpu().registers[13], 0);
            assert!((0..12).all(|i| !m.cpu().tagged(i)));
            assert!(m.stack().iter().all(|&b| b == 0));
            let pair = (m.cpu().registers[0], m.cpu().registers[5]);
            assert_eq!(pair, (tag, detail));
            assert_eq!(m.step(), Err(Failure::Stopped));
            println!(
                "entry={entry} input=({d},{payload}) result={pair:?} steps={}",
                pcs.len()
            );
        }
        assert!(seen.into_iter().all(|hit| hit));
    }
}

#[test]
fn bad_frame_and_call_rejected() {
    let mut image = FIRST.to_vec();
    image[200 + 8 * 8] = 1; // malformed local offset
    assert!(Linked::load(&image[..196], &image[200..], 140, [0, 42]).is_err());
    let mut code = FIRST[..196].to_vec();
    code[176] += 1; // redirect CALL four bytes past PFRAME
    let mut m = Linked::load(&code, &FIRST[200..], 140, [0, 42]).unwrap();
    for _ in 0..9 {
        m.step().unwrap();
    }
    let before = m.cpu().clone();
    assert_eq!(m.step(), Err(Failure::Destination));
    assert_eq!(m.cpu(), &before);
}
