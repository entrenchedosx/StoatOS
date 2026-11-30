//! Pure MMIO layout checks shared by device drivers.
//!
//! Controllers publish register-window offsets in their own capability
//! registers. A broken or hostile controller can report an offset, stride or
//! queue count that places a doorbell or port register outside the BAR that
//! the kernel mapped. The drivers call these helpers before computing any
//! volatile access, so the arithmetic cannot rely on the device telling the
//! truth. They are `no_std` and allocation-free; the same source is included by
//! `tiger-util`'s host test harness.

use core::ops::Range;

/// A checked half-open window inside `limit`.
///
/// Returns `None` for arithmetic overflow or when `start + len` exceeds the
/// mapped BAR. `len == 0` is accepted only when `start <= limit`; callers here
/// always request at least one register.
pub fn checked_window(start: u64, len: u64, limit: u64) -> Option<Range<u64>> {
    let end = start.checked_add(len)?;
    if end <= limit {
        Some(start..end)
    } else {
        None
    }
}

/// NVMe doorbell offset for queue `qid`.
///
/// NVMe allows queue identifiers 0 and 1 in this driver's fixed two-queue
/// layout. The controller's `CAP.DSTRD` is the base-2 logarithm of the doorbell
/// stride in bytes; it reaches a shift in the architectural formula
/// `base + (qid * 2 + completion) * (4 << DSTRD)`. Every step is checked, and
/// the requested dword must end inside the BAR.
pub fn nvme_doorbell_offset(qid: u16, completion: bool, dstrd: u8, base: u64, bar_bytes: u64) -> Option<u64> {
    if qid > 1 {
        return None;
    }
    let stride = 4u64.checked_shl(u32::from(dstrd))?;
    let index = u64::from(qid).checked_mul(2)?.checked_add(u64::from(completion))?;
    let offset = base.checked_add(index.checked_mul(stride)?)?;
    checked_window(offset, 4, bar_bytes).map(|window| window.start)
}

/// Whether both doorbells of both queues fit in the mapped NVMe BAR.
pub fn nvme_doorbell_layout_ok(dstrd: u8, base: u64, bar_bytes: u64) -> bool {
    [0u16, 1].iter().all(|&qid| {
        nvme_doorbell_offset(qid, false, dstrd, base, bar_bytes).is_some()
            && nvme_doorbell_offset(qid, true, dstrd, base, bar_bytes).is_some()
    })
}

fn overlaps(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}

/// Validate the xHCI capability-derived register windows.
///
/// `caplength` is the operational-register offset from the start of BAR0,
/// `rtsoff` and `dboff` are the runtime and doorbell-array offsets. The
/// operational window covers `USBSTS` through the last port-status register,
/// the runtime window covers the interrupter-0 fields through `IMAN`/`ERDP`,
/// and the doorbell window covers slot 0 plus every slot the controller
/// advertises. All windows must be dword-aligned, start after the capability
/// window, lie inside `bar_bytes`, and not overlap one another.
pub fn xhci_layout_ok(
    caplength: u64,
    max_slots: u8,
    max_ports: u8,
    rtsoff: u64,
    dboff: u64,
    bar_bytes: u64,
) -> bool {
    if caplength < 0x40 || caplength % 4 != 0 || max_slots == 0 || rtsoff % 4 != 0 || dboff % 4 != 0 {
        return false;
    }
    let operational_len = 0x400u64.checked_add(u64::from(max_ports).checked_mul(0x10).unwrap_or(u64::MAX)).unwrap_or(u64::MAX);
    let doorbell_len = (u64::from(max_slots) + 1).checked_mul(4).unwrap_or(u64::MAX);
    let Some(operational) = checked_window(caplength, operational_len, bar_bytes) else {
        return false;
    };
    let Some(runtime) = checked_window(rtsoff, 0x40, bar_bytes) else {
        return false;
    };
    let Some(doorbell) = checked_window(dboff, doorbell_len, bar_bytes) else {
        return false;
    };
    let capabilities = 0..caplength;
    runtime.start >= caplength
        && doorbell.start >= caplength
        && !overlaps(&capabilities, &operational)
        && !overlaps(&capabilities, &runtime)
        && !overlaps(&capabilities, &doorbell)
        && !overlaps(&operational, &runtime)
        && !overlaps(&operational, &doorbell)
        && !overlaps(&runtime, &doorbell)
}

/// Boot-time probe for the exact arithmetic used by the real drivers.
///
/// This is not a substitute for exercising a controller: the NVMe and xHCI
/// hardware variants still drive real emulated devices. It does prove that the
/// boundary arithmetic rejects hostile capability values in the same code the
/// drivers call, before any userspace process exists.
pub fn selftest() -> bool {
    const BAR: u64 = 0x4000;
    const NVME_DOORBELL: u64 = 0x1000;
    nvme_doorbell_layout_ok(0, NVME_DOORBELL, BAR)
        && nvme_doorbell_layout_ok(9, NVME_DOORBELL, BAR)
        && !nvme_doorbell_layout_ok(15, NVME_DOORBELL, BAR)
        && nvme_doorbell_offset(2, false, 0, NVME_DOORBELL, BAR).is_none()
        && xhci_layout_ok(0x40, 32, 8, 0x2000, 0x3000, BAR)
        && !xhci_layout_ok(0, 32, 8, 0x2000, 0x3000, BAR)
        && !xhci_layout_ok(0x40, 0, 8, 0x2000, 0x3000, BAR)
        && !xhci_layout_ok(0x40, 32, 8, 0x100, 0x3000, BAR)
        && !xhci_layout_ok(0x40, 32, 8, 0x2000, 0x3ff0, BAR)
        && !xhci_layout_ok(0x40, 32, 8, 0x2000, 0x2000, BAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_nvme_stride_is_rejected() {
        assert!(nvme_doorbell_layout_ok(0, 0x1000, 0x4000));
        assert!(!nvme_doorbell_layout_ok(15, 0x1000, 0x4000));
        assert!(nvme_doorbell_offset(1, true, 15, 0x1000, 0x4000).is_none());
    }

    #[test]
    fn xhci_windows_must_not_overlap_or_leave_the_bar() {
        let bar = 0x4000;
        assert!(xhci_layout_ok(0x40, 32, 8, 0x2000, 0x3000, bar));
        assert!(!xhci_layout_ok(0x40, 32, 8, 0x40, 0x3000, bar));
        assert!(!xhci_layout_ok(0x40, 32, 8, 0x2000, 0x3ff0, bar));
        assert!(!xhci_layout_ok(0x40, 32, 8, 0x2000, 0x2000, bar));
    }

    #[test]
    fn selftest_covers_the_driver_contract() {
        assert!(selftest());
    }
}

