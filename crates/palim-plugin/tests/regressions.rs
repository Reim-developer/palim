//! Aggregated regression tests, one file per case under
//! `tests/regressions/`.

#[path = "regressions/001_EmptyLogFlood.rs"]
mod empty_log_flood;

#[path = "regressions/002_WindowsEntryNames.rs"]
mod windows_entry_names;

#[path = "regressions/003_HostFunctionFuel.rs"]
mod host_function_fuel;

#[path = "regressions/004_ExportCapBeforeStart.rs"]
mod export_cap_before_start;

#[path = "regressions/005_SectionAndItemCaps.rs"]
mod section_and_item_caps;

#[path = "regressions/006_EmptyOutputPointer.rs"]
mod empty_output_pointer;

#[path = "regressions/007_WriteGuestFreeOnFailure.rs"]
mod write_guest_free_on_failure;
