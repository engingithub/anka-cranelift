// Use Anka's private heap scope and exact-context allocation reply.
// The isolated machine runs one application and has no other owners.
pub fn collection_fabric(base: usize) -> super::fabric::Fabric {
    use super::placement::{PhysicalExtent, VirtualExtent};
    use super::scoped_pointers::heap::{HeapPlacementLimits, RegistryLimits};
    super::fabric::Fabric::with_private_heap(
        base + 65536,
        RegistryLimits {
            slots: 256,
            scopes: 64,
            owners: 4,
            cleanup: 16,
            global_bytes: 1 << 24,
        },
        HeapPlacementLimits {
            physical_pool: PhysicalExtent {
                base: base as u64,
                size: 65536,
            },
            physical_claims: 16,
            virtual_window: VirtualExtent {
                base: 0x400000,
                size: 65536,
            },
            per_owner_claims: 16,
        },
    )
    .unwrap()
}

pub fn service_collection(
    c: &mut super::core::Anka64Core,
    f: &mut super::fabric::Fabric,
    deny: bool,
) -> Option<(u64, u64)> {
    let (w, k) = c.protected_syscall_image()?;
    if w[0] != super::os::SYS_ALLOC_LAYOUT {
        return None;
    }
    assert!(k[..3].iter().all(Option::is_none));
    assert_eq!(w[2..5], [0; 3]);
    assert!(w[1] > 0 && w[5].is_power_of_two());
    let owner = c.heap_owner().unwrap();
    let event = c.prepare_replacement_event(owner).unwrap();
    if deny {
        c.commit_replacement_event(event, None, 1)
    } else {
        let obj = f.replacement_object().unwrap();
        let registry = &mut f.scoped_pointers;
        let account = registry
            .heap_account(owner)
            .unwrap_or_else(|| registry.admit_owner(owner, 65536).unwrap());
        let r = registry
            .reserve_heap(account, w[1], registry.revision())
            .unwrap();
        f.publish_replacement(c, owner, event, r, obj, w[5], None)
            .unwrap();
    }
    c.pc = c.event_return().unwrap();
    Some((w[1], w[5]))
}
