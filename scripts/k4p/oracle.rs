// Only appended to the temporary reference kernel.
pub fn k4p_retire(k: &mut Kernel) {
    k.processes[0].core.retire_all_pointer_frames(&mut k.fabric);
}

// A retained tag is not proof of authority. Check the live scope and its
// owner through Anka's own scoped-pointer table, including after PUNFRAME.
pub fn k4p_live(c: &Anka64Core, f: &Fabric) -> u8 {
    let mut mask = 0;
    for pair in 0..6 {
        if let Ok(Some(pointer)) = c.authenticated_pointer(f, pair * 2) {
            if f.scoped_pointers
                .read_span(pointer, c.domain.0, c.context_identity(), 8)
                .is_ok()
            {
                mask |= 1 << pair;
            }
        }
    }
    mask
}
