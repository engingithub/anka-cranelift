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
    let replace = w[0] == super::os::SYS_REALLOC;
    if !replace && w[0] != super::os::SYS_ALLOC_LAYOUT {
        return None;
    }
    let owner = c.heap_owner().unwrap();
    assert!(k[0].is_none() && k[2].is_none());
    assert!(w[1] > 0 && w[5].is_power_of_two());
    let old = k[1];
    if replace {
        let (_, size, align) = f.replacement_source(owner, c.agent, old.unwrap()).unwrap();
        assert_eq!((size, align), (w[4], w[5]));
    } else {
        assert!(old.is_none());
        assert_eq!(w[2..5], [0; 3]);
    }
    let event = c.prepare_replacement_event(owner).unwrap();
    let obj = f.replacement_object().unwrap();
    let registry = &mut f.scoped_pointers;
    let account = registry
        .heap_account(owner)
        .unwrap_or_else(|| registry.admit_owner(owner, 65536).unwrap());
    let before = registry.account_reserved_bytes(account).unwrap();
    let reservation = if deny {
        None
    } else {
        registry
            .reserve_heap(account, w[1], registry.revision())
            .ok()
    };
    if let Some(r) = reservation {
        f.publish_replacement(c, owner, event, r, obj, w[5], old)
            .unwrap();
        if let Some(p) = old {
            assert!(f.authenticate_heap_token(owner, c.agent, p).is_err());
            // The old extent remains charged until cleanup.
            assert_eq!(
                f.scoped_pointers.account_reserved_bytes(account).unwrap(),
                before + w[1].next_multiple_of(4096)
            );
        }
    } else {
        c.commit_replacement_event(event, None, 1);
        if let Some(p) = old {
            assert!(f.authenticate_heap_token(owner, c.agent, p).is_ok());
            assert_eq!(
                f.scoped_pointers.account_reserved_bytes(account).unwrap(),
                before
            );
        }
    }
    c.pc = c.event_return().unwrap();
    Some((w[1], w[5]))
}

// Acknowledge a test free after retirement. The production scheduler
// additionally waits for scrub and refund before resuming the owner.
pub fn service_collection_free(
    c: &mut super::core::Anka64Core,
    f: &mut super::fabric::Fabric,
) -> bool {
    let Some((w, k)) = c.protected_syscall_image() else {
        return false;
    };
    if w[0] != super::os::SYS_FREE {
        return false;
    }
    assert!(k[0].is_none() && k[2].is_none());
    assert_eq!((w[1], w[4], w[5]), (0, 0, 0));
    let owner = c.heap_owner().unwrap();
    let p = k[1].unwrap();
    let event = c.prepare_heap_event(owner).unwrap();
    let token = f.scoped_pointers.heap_free_reservation(p, owner).unwrap();
    let object = f.heap_object_for_pointer(owner, c.agent, p).unwrap();
    f.close_attached_heap(token, owner, object).unwrap();
    assert!(f.authenticate_heap_token(owner, c.agent, p).is_err());
    c.commit_heap_event(event, None, 0, false);
    c.pc = c.event_return().unwrap();
    true
}
