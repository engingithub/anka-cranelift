"""Join reviewed responsibility groups to the pinned HI01 compiler observations."""
import argparse
from collections import Counter
import csv
import hashlib
import io
import json
import re
import runpy
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASE = ROOT / "docs/evidence/hi01"
OUT = BASE.parent / "hi02/sites.tsv"

# Exact receiver and method pairs. A group describes the effect to review,
# not an instruction or a claim that a Rust method runs on the guest.
RULES = """
machine Fabric new with_application_heap with_preprocessor_storage
machine PhysicalPlacementManager new
machine NicController new
registry DeviceRegistry new lookup lookup_mut nonterminal_pair_request_count
device DeviceController acknowledge_attention allowed_rights completion_count consume_completion event_sequence has_autonomous_work nonterminal_pair_request_count requires_attention
registry DeviceController as_nic as_nic_mut
progress DeviceController tick
device BlockController completion_count consume_completion event_sequence free_slot_count has_autonomous_work nonterminal_pair_request_count requires_attention submit
adapter BlockController storage_ref
progress BlockController tick
device NicController acknowledge_attention completion_count consume_completion event_sequence free_slot_count has_autonomous_work nonterminal_pair_request_count peek_rx requires_attention rx_queue_len submit_rx submit_tx tx_frame_count
adapter NicController inject_rx take_tx
progress NicController tick
progress FabricTimer tick
progress Anka64Core step deliver_pending post_device_interrupt post_timer_interrupt
return Anka64Core event_return
context Anka64Core new write_register bind_heap_process context_identity heap_owner protected_application protected_execution_depth_ok native_syscall_identity
admit Anka64Core admit_pointer_program select_pointer_process_entry select_pointer_process_launcher install_pointer compiler_entry_ready compiler_publication_entry
manifest ValidatedPointerProgram from_image
retire Anka64Core retire_all_pointer_frames
event Anka64Core protected_syscall_image write_syscall_result prepare_heap_event valid_heap_event commit_heap_event
typed Anka64Core commit_file_reference commit_literal_reference commit_locale_reference commit_stdio_reference commit_string_cursor commit_aggregate_view
span Anka64Core syscall_read_span syscall_write_span stdio_argument string_byte string_cursor string_span string_state_slot authenticated_pointer aggregate_region aggregate_view
lifetime Anka64Core change_local_lifetime add_application_pointer
mapping AddressMap add add_at references_object resolve resolve_range_single_entry
grant Fabric alloc_authority_id can_alloc_authority_id create_domain derive derive_device_from_authority_id derive_from_authority_id destroy_domain find_authorizing_cap grant grant_device_with_authority_id grant_with_authority_id has_authority_id register_agent remove_by_authority_id try_create_compiler_domain validate_device_authority
object Fabric alloc_object try_alloc_object destroy_object initialize_object mem_size place_object seal_object zero_object_extent
physical Fabric read_physical zero_physical translate
memory Fabric execute_read execute_write
aggregate Anka64Core checked_bit_field
aggregate Fabric aggregate_bytes aggregate_copy aggregate_copy_selected check_union_active commit_union_copy register_aggregate union_aggregate_copy union_view
span Fabric check_heap_file_buffer file_buffer_has_no_pointer_cells heap_object_for_pointer read_heap_bytes write_heap_bytes register_heap_cpu_read register_heap_cpu_write with_private_heap_cpu_work
lifetime Fabric attach_private_heap authenticate_heap_token close_attached_heap has_private_heap initialize_private_heap_chunk private_heap_initialization publish_heap_reply publish_locale_snapshot
cleanup Fabric authenticate_heap_cleanup_job begin_heap_scrub check_heap_service_worker claim_heap_cleanup_job enroll_heap_cleanup_worker heap_cleanup_ready heap_cleanup_snapshot heap_job_object recover_heap_cleanup_job release_clean_heap revoke_heap_cleanup_job retire_heap_authority scrub_heap_chunk scrub_retired_private_memory
compiler Fabric compiler_heap_owner_released compiler_provenance_quiescent describe_compiler_region publish_compiler_artifact publish_compiler_region read_compiler_capacity_reply read_compiler_provenance_chunk
account Fabric application_run_storage_ok application_trace_storage_bytes collect_admitted_compiler_trace collect_application_run_trace discard_completed_compiler_trace install_compiler_trace prepare_application_trace prepare_compiler_trace prepare_preprocessor_trace preprocessor_trace_within_bounds
span ScopedPointer union_guard words
lifetime ScopedPointers abort_heap add_heap_pointer admit_owner admit_owner_with_storage close_owner heap_account heap_free_reservation heap_physical_pool is_heap_pointer issue_opaque opaque_owner reserve_heap retire_opaque
account ScopedPointers check_host_storage global_storage_limit release_host_storage reserve_host_storage reserve_transient_host_storage revision
cleanup ScopedPointers fence_cleanup_worker_record heap_cleanup_capacity heap_job release_closed_heap_accounts remove_cleanup_worker_record
"""
WRITES = {
    ("os.rs", 1417): "context", ("os.rs", 1427): "context",
    ("os.rs", 1461): "context", ("os.rs", 2588): "progress",
    ("os.rs", 5719): "return", ("os.rs", 5720): "return",
    ("os/compiler_retry/admission.rs", 151): "context",
}
CALLBACK = "os/compiler_retry/publication/consumer/published/storage/launch.rs"


def rules(text):
    result = {}
    for line in text.strip().splitlines():
        group, receiver, *methods = line.split()
        for method in methods:
            key = receiver + "::" + method
            if key in result:
                raise ValueError("duplicate rule " + key)
            result[key] = group
    return result


def classify(row, lookup):
    kind = row["kind"]
    loc = row["file"], int(row["line"])
    if kind == "call":
        return lookup["::".join(row["target"].split("::")[-2:])]
    if kind == "field-write" and loc in WRITES:
        return WRITES[loc]
    if kind == "indirect" and loc[0] == CALLBACK and loc[1] in (164, 175):
        return "policy"
    raise ValueError("unreviewed interaction " + str(loc))


def check_groups(document, counts):
    groups = {}
    for group, count in re.findall(r"^\| ([a-z]+) \| (\d+) \|", document, re.M):
        if group in groups:
            raise ValueError("duplicate group " + group)
        groups[group] = int(count)
    if groups != dict(counts):
        raise ValueError("HI02 document and site counts differ")


def render():
    data = (BASE / "sites.tsv").read_bytes()
    receipt = json.loads((BASE / "default.json").read_text())
    if hashlib.sha256(data).hexdigest() != receipt["sites_sha256"]:
        raise ValueError("HI01 table changed")
    lookup = rules(RULES)
    stream = io.StringIO()
    writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
    writer.writerow(["hi01_line", "group", "file", "line", "column", "kind", "target"])
    counts, kinds, targets = Counter(), Counter(), set()
    reader = csv.DictReader(io.StringIO(data.decode()), delimiter="\t")
    for row in reader:
        if row["group"] != "os" or row["kind"] in {
                "route", "passes-machine-value", "read/borrow", "borrow-mut"}:
            continue
        group = classify(row, lookup)
        counts[group] += 1
        kinds[row["kind"]] += 1
        if row["kind"] == "call":
            targets.add(row["target"])
        writer.writerow([reader.line_num, group, *(row[k] for k in
                         ("file", "line", "column", "kind", "target"))])
    reviewed = {"::".join(t.split("::")[-2:]) for t in targets}
    if reviewed != set(lookup) or len(targets) != receipt["os_targets"] or kinds != {"call": 960, "field-write": 7, "indirect": 2}:
        raise ValueError("review target coverage and inventory scope")
    return stream.getvalue(), counts


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    table, counts = render()
    check_groups((ROOT / "docs/HI02.md").read_text(), counts)
    if args.record:
        OUT.write_text(table)
    if OUT.read_text() != table:
        raise SystemExit("HI02 classification drift")
    print(dict(sorted(counts.items())))
    audit = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
    live = audit["pin"](audit["ANKA"])
    baseline = json.loads((BASE / "default.json").read_text())["inputs"]
    changed = sorted(k for k in baseline if live.get(k) != baseline[k])
    print("Changes since HI01 default:", changed)
    if set(changed) - {"theories", "scripts", "userspace"}:
        raise SystemExit("Review input drift before using this classification for current Anka")
