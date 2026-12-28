// Test-only service policy. Pending bits 1/2 are queued PAT requests,
// 4 is unrelated traffic, 8 is the prepared device transaction.
// Never count a masked opportunity against the bypass budget.
#[test]
#[ignore = "AT08 trace exporter"]
fn pat08_progress() {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(
        std::fs::File::create_new(std::env::var_os("AT08_OUTPUT").unwrap()).unwrap(),
    );
    let mut rig = Rig::new();
    let mut previous = 0;
    for g in 1..=64u64 {
        let mode = (g - 1) % 4;
        let epoch = rig.begin();
        assert!(epoch > previous);
        previous = epoch;
        let mut pending = 11u8;
        let mut valid = true;
        let mut bypass = [0; 2];
        let mut traffic = 0;
        let mut tick = 0;
        let mut cursor = if mode == 0 { 0 } else { 2 };
        let mut suspended = mode == 2;
        macro_rules! row {
            ($event:expr,$eligible:expr,$winner:expr,$id:expr,$old:expr) => {{
                let id: u64 = $id;
                writeln!(
                    out,
                    "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                    g,
                    mode,
                    tick,
                    $event,
                    id,
                    $eligible,
                    $winner,
                    pending,
                    pending.count_ones(),
                    valid as u8,
                    bypass[0],
                    bypass[1],
                    rig.value(),
                    traffic,
                    rig.device(),
                    $old,
                    epoch
                )
                .unwrap();
            }};
        }
        row!("close", 0, 0, 0, 0);
        assert!(!rig.retire(pending));
        if suspended {
            rig.pause();
            row!("irq", 0, 0, g * 100 + 1, 0);
        }
        while pending & 3 != 0 {
            assert!(tick < 20);
            if suspended && tick == 4 {
                rig.resume();
                suspended = false;
                row!("return", 0, 0, g * 100 + 1, 0);
            }
            let eligible = 4 | (pending & if suspended { 2 } else { 3 });
            let unfair = mode == 0 && tick < 8;
            let winner = if unfair {
                4
            } else {
                let slot = (0..3)
                    .map(|i| (cursor + i) % 3)
                    .find(|i| eligible & (1 << i) != 0)
                    .unwrap();
                cursor = (slot + 1) % 3;
                1 << slot
            };
            tick += 1;
            for (i, n) in bypass.iter_mut().enumerate() {
                if eligible & (1 << i) != 0 && winner != 1 << i {
                    *n += 1;
                }
                if mode != 0 {
                    assert!(*n <= 2);
                }
            }
            if winner == 4 {
                traffic += 1;
                rig.other(traffic);
                row!("other", eligible, winner, g * 100 + 10 + traffic, 0);
            } else {
                let i = if winner == 1 { 0 } else { 1 };
                let receipt = rig.execute(i);
                assert_eq!(receipt.is_some(), valid);
                pending &= !winner;
                row!(
                    if valid { "commit" } else { "fault" },
                    eligible,
                    winner,
                    g * 100 + winner as u64,
                    receipt.unwrap_or(0)
                );
                if mode == 3 && valid {
                    rig.revoke(epoch);
                    valid = false;
                    row!("revoke", 0, 0, 0, 0);
                }
            }
        }
        assert_eq!(pending, 8);
        rig.cancel();
        row!("cancel", 0, 0, g * 100 + 8, 0);
        for _ in 0..5 {
            tick += 1;
            assert!(!rig.retire(pending));
            traffic += 1;
            rig.other(traffic);
            row!("blocked", 4, 4, g * 100 + 10 + traffic, 0);
        }
        let complete = g % 2 == 1;
        rig.finish(complete);
        pending = 0;
        row!(
            if complete { "complete" } else { "confirm" },
            0,
            8,
            g * 100 + 8,
            0
        );
        assert!(rig.retire(pending));
        valid = false;
        row!("scrub", 0, 0, 0, 0);
        rig.late();
        row!("stale", 0, 0, g * 100 + 8, 0);
    }
    out.flush().unwrap();
}
