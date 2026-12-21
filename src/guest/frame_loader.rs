//! Compare the public VM admission path with kernel boot on the same guest.
use super::*;
use crate::{allocate, encoding, plan, Pressure};
use anka::anka64::state::{AgentId, AgentKind, CoreId, Permissions};

pub(super) fn realm(code: &[u8], metadata: &[u8], top: u64) -> (Anka64Core, Fabric) {
    let (mut fabric, text, offset) = seal(code, metadata).unwrap();
    let stack = fabric.alloc_object("stack", 0x1000, ObjectKind::Memory);
    assert!(fabric.place_object(stack, 0x10000));
    let domain = fabric.create_domain();
    let size = code.len() as u64;
    fabric
        .grant(domain, text, 0, size, Permissions::RX)
        .unwrap();
    fabric
        .grant(
            domain,
            text,
            offset,
            metadata.len() as u64,
            Permissions::READ,
        )
        .unwrap();
    fabric
        .grant(domain, stack, 0, 0x1000, Permissions::RW)
        .unwrap();
    let mut core = Anka64Core::new(AgentId(0), domain);
    fabric.register_agent(core.agent, AgentKind::Cpu(CoreId(0)), domain);
    core.address_map.add(0, size, text);
    core.address_map
        .add_at(offset, metadata.len() as u64, text, offset);
    core.address_map.add(top - 0x1000, 0x1000, stack);
    (core, fabric)
}

#[test]
fn vm_and_kernel_agree_on_both_layouts() {
    let (f, out) = allocate(Pressure::new()).unwrap();
    for frame in [Frame::fixture(), Frame::independent()] {
        let plan = plan::lower(&f, &out, &frame).unwrap();
        let bytes = encoding::assemble(&plan).unwrap();
        let edited = allocated(frame.layout, &out, &plan, &bytes).unwrap();
        for (guest, pressure) in [(reference(frame.layout), false), (edited, true)] {
            let expected = execute(&guest, &frame, pressure).unwrap();
            assert_eq!(expected, ResultBytes { a: 42, c: 73 });
            let mut metadata = frame.metadata(guest.code.len() as u64).unwrap();
            for with_calls in [true, false] {
                if !with_calls {
                    // Drop only the empty TC144 call table.
                    let tail = [144u64, 1, 32, 0]
                        .into_iter()
                        .flat_map(u64::to_le_bytes)
                        .collect::<Vec<_>>();
                    metadata = metadata.strip_suffix(tail.as_slice()).unwrap().to_vec();
                }
                let (mut core, mut fabric) = realm(&guest.code, &metadata, frame.stack_top());
                let top = frame.stack_top();
                core.admit_frame_image(&mut fabric, &guest.code, &metadata, top - 0x1000, top)
                    .unwrap();
                assert_eq!(core.frame_observation(), Some((0, 0)));
                assert_eq!(
                    step_guest(&guest, frame.layout, pressure, &mut core, &mut fabric).unwrap(),
                    expected
                );
            }
        }
    }
}

#[test]
fn vm_rejects_version_six_before_execution() {
    let frame = Frame::independent();
    let guest = reference(frame.layout);
    let mut metadata = frame.metadata(guest.code.len() as u64).unwrap();
    metadata[8..16].copy_from_slice(&6u64.to_le_bytes());
    let (mut core, mut fabric) = realm(&guest.code, &metadata, frame.stack_top());
    let top = frame.stack_top();
    let before = core.r;
    assert!(core
        .admit_frame_image(&mut fabric, &guest.code, &metadata, top - 0x1000, top)
        .is_err());
    assert_eq!(core.frame_observation(), None);
    assert_eq!(core.pc, 0);
    assert_eq!(core.r, before);
}
