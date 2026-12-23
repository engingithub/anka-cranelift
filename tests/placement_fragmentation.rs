//! Reference allocator experiment. No live moves or guest application code.
//! Each set bit denotes one independent live object occupying one page.
use anka::anka64::{
    fabric::Fabric,
    placement::{PhysicalPlacementManager, PlacementError, PLACEMENT_PAGE_SIZE as PAGE},
    state::ObjectKind,
};

// The target is a contiguous run of k pages. Each movable occupant can
// be copied to a distinct free page outside that run because four pages
// are free and k <= 4. This lower bound is exact for one-page objects.
// It assumes no competing allocations, spare metadata or transfer costs.
fn minimum_moves(live: u16, pinned: u16, k: usize) -> Option<usize> {
    (0..=8 - k)
        .map(|i| ((1u16 << k) - 1) << i)
        .filter(|window| window & pinned == 0)
        .map(|window| (window & live).count_ones() as usize)
        .min()
}

// Independently test achievability by enumerating every possible final
// occupancy, preserving all pins. Count the live pages that must leave.
fn by_final_layout(live: u16, pinned: u16, k: usize) -> Option<usize> {
    (0u16..256)
        .filter(|m| m.count_ones() == 4 && m & pinned == pinned)
        .filter(|m| (0..=8 - k).any(|i| (i..i + k).all(|j| m & (1 << j) == 0)))
        .map(|m| (live & !m).count_ones() as usize)
        .min()
}

#[test]
fn compare_first_fit_and_ideal_compaction() {
    for (k, expected, with_pins) in [
        (3, [25, 45, 0, 0], [150, 228, 27, 15]),
        (4, [5, 45, 20, 0], [30, 165, 75, 150]),
    ] {
        // Bins are zero, one, two moves and impossible, respectively.
        let mut counts = [0; 4];
        let mut pinned_counts = [0; 4];
        for live in (0u16..256).filter(|m| m.count_ones() == 4) {
            let mut f = Fabric::new((9 * PAGE) as usize);
            let mut pm = PhysicalPlacementManager::new(PAGE, 8 * PAGE).unwrap();
            let mut ids = Vec::new();
            for i in 0..8 {
                let id = f.alloc_object("page", PAGE, ObjectKind::Memory);
                let extent = pm.allocate_and_place_object(&mut f, id).unwrap();
                assert_eq!(extent.base, (i + 1) * PAGE);
                ids.push(id);
            }
            for (i, id) in ids.into_iter().enumerate() {
                if live & (1 << i) == 0 {
                    f.destroy_object(id);
                    pm.release_unplaced(&f, id).unwrap();
                }
            }
            assert_eq!(pm.free_bytes(), 4 * PAGE);
            let n = k as u64 * PAGE;
            let request = f.alloc_object("run", n, ObjectKind::Memory);
            let before = pm.clone();
            let result = pm.allocate_and_place_object(&mut f, request);
            let moves = minimum_moves(live, 0, k).unwrap();
            assert_eq!(by_final_layout(live, 0, k), Some(moves));
            counts[moves] += 1;
            if moves == 0 {
                assert_eq!(result.unwrap().size, n);
            } else {
                assert_eq!(result, Err(PlacementError::OutOfMemory));
                assert_eq!(pm, before);
                assert_eq!(f.physical_base(request), None);
            }
            for pins in (0u16..256).filter(|m| m.count_ones() == 2 && m & live == *m) {
                let best = minimum_moves(live, pins, k);
                assert_eq!(best, by_final_layout(live, pins, k));
                pinned_counts[best.unwrap_or(3)] += 1;
            }
        }
        println!("{k} pages: no pins {counts:?}, two pins {pinned_counts:?}");
        assert_eq!(counts, expected);
        assert_eq!(pinned_counts, with_pins);
    }
}
