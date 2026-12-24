use mcpur2::boot::entry::contexts::Contexts;
const ROM: &[u8] = include_bytes!("../../docs/evidence/k4l2/launch.bin");
const IMAGE: &[u8] = include_bytes!("../../docs/evidence/k4p/user.bin");

#[test]
fn guest_creates_retires_and_reuses_one_slot() {
    let mut b = Contexts::launch(ROM, IMAGE, 76).unwrap();
    let mut trace = Vec::new();
    let mut traps = 0;
    while !b.halted() {
        assert!(trace.len() < 1000);
        let pc = b.pc() as usize;
        let bytes = if let Some((slot, u)) = b.active_user() {
            let (mask, depth, target) = u.authority();
            trace.push(format!("{slot}:{pc}:{mask}:{depth}:{target}"));
            if pc == 0 {
                assert_eq!(u.cpu().registers[..15], [0; 15]);
            }
            if pc == 36 {
                traps += 1;
            }
            IMAGE
        } else {
            trace.push(pc.to_string());
            ROM
        };
        let step = b.step().unwrap_or_else(|e| panic!("pc={pc} {e:?}"));
        assert_eq!(step.word.to_le_bytes(), bytes[pc..pc + 4]);
    }
    assert_eq!(traps, 2);
    assert_eq!(
        trace.join(" "),
        include_str!("../../docs/evidence/k4l2/launch.trace").trim()
    );
    assert_ne!(b.registers()[83], b.registers()[85]);
    assert_ne!(b.registers()[84], b.registers()[87]);
}

#[test]
fn no_legacy_selection_or_descriptor_write() {
    for slot in [4, 6, 7, 15, 75, 76, 77, 78, 79, 80] {
        let rom: Vec<_> = [0x5b005000u32, 0x58000001, 0x84300000 | slot * 8]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut b = Contexts::launch(&rom, IMAGE, 76).unwrap();
        b.step().unwrap();
        b.step().unwrap();
        assert!(b.step().is_err());
        assert!(b.active_user().is_none());
    }
}

#[test]
fn malformed_root_objects_are_rejected() {
    for index in [0, 76, 80, 423] {
        let mut image = IMAGE.to_vec();
        image[index] ^= 1;
        assert!(Contexts::launch(ROM, &image, 76).is_err());
    }
}
