//! FM16.03 bounded replay. Exercise both physical orientations and
//! every interruption byte of an image containing two cells and a tail.
use mcpur2::{Access, Attempt, Decision, Fabric, Fault, Image, Outcome, Port};
use Port::{Cpu, Dma};

const N: usize = 19;

fn start(side: usize) -> (Fabric, Attempt, Image) {
    let mut f = Fabric::new(N, false);
    if side == 1 {
        assert_eq!(f.relocate(), Decision::Published);
    }
    // One posted effect clears the second tag and changes payload. The
    // copy must wait for this last writer even after the gate closes.
    let t = f.issue(Dma, 1, Access::Write, 12, 2).unwrap();
    f.prepare(t).unwrap();
    f.reply_write(t, &[0xca, 0xfe]).unwrap();
    let id = f.close().unwrap();
    assert_eq!(f.begin_copy(id), Err(Fault::Busy));
    f.fence(Dma, t).unwrap();
    let src = f.images()[side].clone();
    assert_eq!(src.tags, [true, false, false]);
    f.begin_copy(id).unwrap();
    (f, id, src)
}

fn prefix(f: &Fabric, side: usize, src: &Image, end: usize) {
    assert_eq!(f.images()[side], *src);
    assert_eq!(f.base(), (side + 1) * 4096);
    assert_eq!(f.epoch(), side as u64);
    let mut expected = Image::clean(N);
    for i in 0..end {
        expected.data[i] = src.data[i];
        expected.initialized[i] = src.initialized[i];
        if i % 8 == 7 {
            expected.tags[i / 8] = src.tags[i / 8];
        }
    }
    assert_eq!(f.images()[1 - side], expected);
}

fn waiting(f: &mut Fabric, id: Attempt) {
    let snapshot = f.clone();
    assert_eq!(f.recover(id), Err(Fault::Busy));
    assert_eq!(f.publish(id), Err(Fault::Phase));
    assert_eq!(f.reclaim(id), Err(Fault::Phase));
    assert_eq!(f.relocate(), Decision::Deferred);
    for p in [Cpu, Dma] {
        assert_eq!(f.issue(p, 1, Access::Read, 0, 1), Err(Fault::Busy));
    }
    assert_eq!(*f, snapshot);
}

fn aborted(f: &mut Fabric, id: Attempt, side: usize, src: &Image) {
    assert_eq!(f.publish(id), Err(Fault::Phase));
    assert_eq!(f.recover(id), Ok(Outcome::Aborted));
    assert_eq!(f.recover(id), Err(Fault::Phase));
    prefix(f, side, src, 0);
}

fn report() -> String {
    let mut timeouts = 0;
    let mut failures = 0;
    let mut forward = 0;
    for side in 0..2 {
        let (mut f, id, src) = start(side);
        for cut in 0..=N {
            if cut > 0 {
                f.copy_to(id, cut).unwrap();
            }
            prefix(&f, side, &src, cut);
            waiting(&mut f, id);
            for end in cut..=N {
                let mut q = f.clone();
                q.interrupt(id).unwrap();
                waiting(&mut q, id);
                if end > cut {
                    q.copy_to(id, end).unwrap();
                }
                prefix(&q, side, &src, end);
                waiting(&mut q, id);
                // Even a full, successful late report must abort.
                q.copy_fence(id, end == N).unwrap();
                aborted(&mut q, id, side, &src);
                timeouts += 1;
            }
            for success in [false, true] {
                if success && cut == N {
                    continue;
                }
                let mut q = f.clone();
                q.copy_fence(id, success).unwrap();
                aborted(&mut q, id, side, &src);
                failures += 1;
            }
        }
        f.copy_fence(id, true).unwrap();
        let mut interrupted = f.clone();
        interrupted.interrupt(id).unwrap();
        aborted(&mut interrupted, id, side, &src);
        let mut revoked = f.clone();
        revoked.revoke();
        assert_eq!(revoked.publish(id), Err(Fault::Denied));
        aborted(&mut revoked, id, side, &src);
        assert!(!revoked.live());

        f.publish(id).unwrap();
        for order in [[Cpu, Dma], [Dma, Cpu]] {
            for cut in 0..=2 {
                for destroy in [false, true] {
                    let mut q = f.clone();
                    for p in &order[..cut] {
                        q.invalidate(id, *p).unwrap();
                    }
                    q.interrupt(id).unwrap();
                    if destroy {
                        q.destroy();
                        assert_eq!(q.release(), Err(Fault::Busy));
                    }
                    assert_eq!(q.reclaim(id), Err(Fault::Phase));
                    assert_eq!(q.publish(id), Err(Fault::Phase));
                    for p in &order[..cut] {
                        assert_eq!(q.invalidate(id, *p), Err(Fault::Phase));
                    }
                    for p in &order[cut..] {
                        assert_eq!(q.recover(id), Err(Fault::Busy));
                        assert_eq!(q.images(), &[src.clone(), src.clone()]);
                        q.invalidate(id, *p).unwrap();
                    }
                    assert_eq!(q.recover(id), Ok(Outcome::Committed));
                    assert_eq!(q.recover(id), Err(Fault::Phase));
                    assert_eq!(q.base(), (2 - side) * 4096);
                    assert_eq!(q.epoch(), side as u64 + 1);
                    assert_eq!(q.images()[side], Image::clean(N));
                    assert_eq!(q.images()[1 - side], src);
                    assert_eq!(q.live(), !destroy);
                    if destroy {
                        q.release().unwrap();
                    }
                    forward += 1;
                }
            }
        }
    }
    format!("2 orientations, {N} bytes, 20 interruption positions\n{timeouts} timeout and late progress schedules -> abort\n{failures} failed or short final reports -> abort\n4 fenced pre-publication interruptions or revocations -> abort\n{forward} post-publication faults -> commit after both invalidations\n")
}
fn main() {
    print!("{}", report());
}

#[test]
fn recovery_matrix() {
    assert_eq!(report(), include_str!("../evidence/recovery.txt"));
}
