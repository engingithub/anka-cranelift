// Test adapter compiled only in the temporary Anka reference crate.
pub fn k3_window(k: &Kernel, used: u64) -> [u64; 41] {
    let c = &k.processes[0].core;
    let (words, kinds) = c.protected_syscall_image().unwrap();
    let mut port = [0; 41];
    port[..6].copy_from_slice(&words[..6]);
    for i in 0..3 {
        port[6 + i] = kinds[i].is_some() as u64;
    }
    port[9] = used;
    if let Some(p) = kinds[1] {
        if p.words() == [words[2], words[3]] && words[4] <= 8 {
            if let Ok((obj, off)) = c.syscall_read_span(&k.fabric, p, words[4]) {
                let addr = k.fabric.translate(obj, off).unwrap();
                port[10] = 1;
                port[32..].fill(1);
                for i in 0..words[4] {
                    port[11 + i as usize] = k.fabric.read_physical(addr + i, 1)[0] as u64;
                }
            }
        }
    }
    port
}
pub fn k3_reply(c: &mut Anka64Core) {
    c.write_syscall_result(0, c.r[0]);
}
pub fn k3_oracle(k: &mut Kernel) -> (u64, Vec<u8>) {
    k.handle_syscall(0);
    (k.processes[0].core.r[0], k.byte_output.clone())
}
