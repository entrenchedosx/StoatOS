# Persistent storage

StoatOS mounts a dedicated virtio block data disk at `/home`. Stoat Notes,
Stoat Files and terminal filesystem commands use the VFS, so their normal
operations on `/home/stoat/...` reach this mount. Desktop settings are stored
at `/home/stoat/stoat-desktop.conf`. The initramfs root, `/etc`, `/tmp` and
generated `/sys` remain separate; `/tmp` is intentionally volatile.

## Disk transport

`kernel/src/drivers/virtio_blk.rs` enumerates PCI configuration space and uses
the legacy I/O-port transport of a transitional virtio-blk device. QEMU must
attach the writable image with:

```text
-drive if=none,id=data,format=raw,cache=writeback,file=build/data.img
-device virtio-blk-pci,drive=data,disable-modern=on,serial=STOATDATA
```

`cargo xtask run` supplies these arguments automatically. The boot image is a
different virtio device. GET_ID selects `STOATDATA` independently of PCI order;
the driver never writes sectors of a device with a different identifier.

Queue 0 uses one three-descriptor request at a time and a private contiguous
DMA arena. Sector reads/writes are capacity checked; v2 also uses bounded
4 KiB transfers through the same descriptor chain, reducing a file-block
operation from eight device requests to one. Transfer length, sector alignment,
overflow and complete end sector are validated before DMA publication. The
driver negotiates FLUSH and refuses read-only devices or devices lacking
flush support. Completion polling is bounded by wall-clock time: the kernel
calibrates the TSC against PIT channel 2 at boot (about 20 ms, interrupts off)
and gives each request a 10 s hang deadline and each reset wait 1 s. Without a
usable TSC it falls back to a large iteration count. A timeout poisons the
device, which retains its DMA arena until an acknowledged reset; an
unacknowledged reset deliberately leaks the arena rather than freeing memory
still accessible by the device. Completion is interrupt-driven, with a bounded
poll when the caller cannot sleep.

The first version used a 2 000 000-iteration limit. That expired within tens of
milliseconds under software emulation, so the first slow host flush poisoned the
disk and every later write failed (observed: `mkdir` failing right after a
burst of window activity). A bound that means "hung" has to be time, not a
count. `/sys/storage` now also reports `io_requests`, `io_total_us`,
`io_mean_us` and `io_slowest_us` measured with that clock (all zero when the TSC
is uncalibrated).

Filesystem calls run on the kernel's filesystem worker and take a sleeping
mutex (`KMutex`), so a blocked write parks its caller. The virtio request sleeps
until the completion interrupt, with a poll fallback where sleeping is not
allowed. A long write can still delay other filesystem callers; this transport
is for single-CPU QEMU use, not a general hardware storage stack.

The request layout follows the [OASIS virtio block specification](https://docs.oasis-open.org/virtio/virtio/v1.0/cs04/virtio-v1.0-cs04.html).

## Stoat Snapshot FS v1

This remains a compatibility mount for existing v1 data images. New blank disks
use **Stoat COW FS v2**. Existing v1 images
are never automatically converted or expanded. To migrate, copy documents to
a separately created v2 image using host tooling or an explicit application
copy; retain the original image until the copy has been verified.

This initial format was chosen to reuse the existing host-tested ustar parser
and RAM filesystem rather than combine a new FAT allocator with the first
DMA driver. It is explicit, versioned, and independent of the boot FAT32
partition. It is **not FAT32** and cannot be mounted by host FAT drivers.

The disk is split into two equal banks (`sector_count / 2` sectors each).
Each bank starts with one 512-byte header followed by a complete ustar tree.
Little-endian header fields are:

| Offset | Bytes | Value |
| --- | --- | --- |
| 0 | 8 | ASCII `STOSNAP1`. The reader also accepts `TGRSNAP1`. |
| 8 | 4 | Format version 1 |
| 12 | 4 | Reserved, zero |
| 16 | 8 | Monotonically increasing generation, starts at 1 |
| 24 | 8 | Archive length in bytes |
| 32 | 4 | IEEE CRC-32 of the archive |
| 36 | 4 | IEEE CRC-32 of header bytes 0 through 35 |
| 40 | 472 | Reserved, zero |

Mount validates each header, archive bounds, payload checksum and tar content,
then chooses the highest valid generation. Both zeroed headers indicate a
new volume; the initial tree is copied from the initramfs `/home`. An unknown
or corrupt nonblank volume is refused, never automatically reformatted.
If the disk cannot be mounted, boot continues with a logged **VOLATILE** home.
The About window and terminal `about` report the actual mount state.

Each mutation clones the RAM tree, applies the operation, serialises the
result into the inactive bank, flushes the payload, writes its header, then
flushes again before reporting success. On failure the in-memory mutation is
rolled back and further writes fail until remount. Reads of the last accepted
tree remain available. Successful writes, creation, append and deletion thus
all persist through a normal complete reboot.

Limits: at most a 4 MiB archive including tar headers/padding, ustar-compatible
paths (up to 255 bytes with valid name/prefix splits), no links or permissions,
no concurrent filesystem transactions, and whole-tree write amplification.
Some interrupted-write cases recover through the previous bank. **Crash
consistency and power-loss durability are not claimed**: torn sectors, device
cache semantics and arbitrary power loss have not been exhaustively tested.

## Stoat COW FS v2

The native v2 format removes the 4 MiB snapshot limit without loading file
contents into a RAM tree or rewriting every document on each save. It retains
the bounded virtio transport and CRC-32 implementation. A small native format
was chosen over adding a second unverified FAT allocation and recovery stack
during the userspace migration. It is **not FAT32** and requires StoatOS or
StoatOS host tooling to read it.

Files use 4 KiB copy-on-write blocks. A partial read fetches only touched blocks
and checks each whole-block CRC before copying output. A partial write allocates
replacement blocks for touched regions; untouched file blocks remain shared
between successive metadata generations. Gaps are sparse zero blocks. Truncate
shrinks or extends files; a partially retained last block is copied and zeroed
so removed bytes cannot reappear on later extension. Directory and file renames
are one metadata transaction. File-to-file rename replacement is supported for
atomic staged saves; replacing a directory is rejected.

The metadata tree contains UTF-8 full paths, file/directory kinds, logical sizes
and ordered block references. Directory listings are sorted by path. Mount
rejects malformed paths, missing directory parents, duplicated paths or physical
blocks, invalid sizes and out-of-range references before accepting a tree.
Metadata is bounded to 512 KiB and 4096 entries. Supported images range from
slightly more than 1 MiB to 1 GiB; 64 MiB or larger is recommended. The image's
physical capacity, metadata overhead and space retained for recovery determine
usable space. Logical file size is bounded by the data region. Metadata limits
may be reached before disk capacity, especially with long names or many sparse
files. Out-of-space operations return `NoSpace` without discarding accepted data.

### Layout

All sector numbers use 512-byte sectors. Integers are little endian.

| Sectors | Contents |
| --- | --- |
| 0, 1 | Alternating superblocks |
| 2..7 | Reserved |
| 8..1031 | Metadata bank 0 (512 KiB maximum) |
| 1032..2055 | Metadata bank 1 (512 KiB maximum) |
| 2056 onward | 4 KiB file blocks, eight sectors each |

Superblock fields:

| Offset | Bytes | Value |
| --- | --- | --- |
| 0 | 8 | ASCII `STOACOW2`. The reader also accepts `TIGRCOW2`. |
| 8 | 4 | Format version 2 |
| 12 | 4 | Reserved zero |
| 16 | 8 | Monotonic generation, starts at 1 |
| 24 | 8 | Exact device sector count |
| 32 | 4 | Metadata byte length, 8..524288 |
| 36 | 4 | Metadata CRC-32 |
| 40 | 8 | First data sector, 2056 |
| 48 | 4 | Data block size, 4096 |
| 52 | 4 | CRC-32 of header bytes 0..51 |
| 56 | 456 | Reserved zero |

Metadata begins with `TMD2` and a 32-bit entry count. Each entry stores a one-byte
kind (1=file, 2=directory), a 16-bit path byte length, a 64-bit logical size,
a 32-bit block-reference count, path bytes, then eight-byte block references
(`u32` physical index and `u32` CRC). Physical indices are one-based relative to
sector 2056. Index zero with CRC zero means a sparse zero block. The root is
implicit. A file has exactly `ceil(size/4096)` references; directories have none.

### Commit and recovery

Allocation excludes every block referenced by **either** accepted generation.
The next transaction writes new file blocks and the inactive metadata bank,
flushes them, writes the matching superblock and flushes again. Only then does
the in-memory tree change and the operation report success. Deleted blocks may
remain occupied by the previous generation until a subsequent metadata commit.
Capacity reporting includes these protected blocks rather than advertising them
as writable free space. A full volume can still accept metadata-only removal or
directory operations; one additional metadata transaction retires the recovery
generation and allows reuse.

Mount validates both headers and metadata checksums/structure, choosing the
highest valid generation. Damaged latest metadata falls back to the previous
valid generation. File data CRCs are checked on reads, not by scanning all files
at mount; a corrupt data block returns `Io` rather than silently returning bytes
or falling back to an older whole filesystem. A write or flush failure poisons
the mount for further mutations until remount. Reads retain the last accepted
in-memory metadata. A failed final flush is ambiguous: a new complete generation
may already be on disk despite the reported error.

Only a completely zero-filled disk is automatically initialized. Zero headers
with unknown data elsewhere are rejected after a bounded whole-disk scan. Known
v1 volumes are detected using both legacy header positions and mounted through
the compatibility driver; unknown/corrupt nonblank volumes are never formatted.
This conservative initial scan can add latency to the first boot of a large
blank disk. Once formatted, mount reads only metadata.

**The fault tests establish recovery at the simulated write-request boundaries,
not general crash consistency.** Torn-sector writes, a lying device cache,
controller failure and physical hardware power loss remain unverified. CRC-32
detects accidental corruption and is not cryptographic authentication.

### VFS interface and mount visibility

`FileSystem` and `Vfs` expose bounded `read_at`, `write_at`, `truncate`, `rename`,
`sync`, and `space` operations in addition to existing whole-file APIs. V2 partial
I/O does not allocate a whole file. RAM and v1 compatibility mounts have fallback
partial I/O; these can copy whole files. Cross-mount rename returns `Unsupported`.
`sync` requests a device flush; ordinary v1/v2 successful mutations already
include ordered flushing. `SpaceInfo` reports `total_bytes`, `used_bytes` and
an explicit `persistent` boolean. RAM space accounting reports volatile capacity.
`/sys/mounts` lists `<kind> on <path>` lines. `/sys/storage` is labelled as a
capacity snapshot taken at mount, not live free-space accounting.

The filesystem serialises mutations under a sleeping mutex. A large transaction
can delay other filesystem callers; partial I/O reduces transfer and allocation
size but does not make this an asynchronous storage subsystem.

## Reproducible checks

```text
cargo test -p stoat-vfs
cargo test -p stoat-util disk::
cargo xtask data-image
cargo xtask smoke --tcg
cargo xtask hardware --tcg --mem 512
```

The portable snapshot tests exercise remount after creation/update/append and
deletion, checksum corruption fallback, refusal of unknown volumes, write
failure rollback, poisoning, capacity errors and CRC-32's reference vector.
The QEMU smoke scenario saves a document through Notes, shuts down the full
machine, boots a second QEMU with the same data image, and reopens the file.
The actual executed integration results are recorded in `STATUS.md` and the
generated smoke report; the command above is not itself a claim of passage.

The v2 host tests additionally write and remount a 6 MiB + 33 byte file on a
64 MiB disk, update across a 4 KiB boundary, verify sparse extension/truncation,
directory rename/delete and atomic file replacement, fill a small volume and
reuse retired blocks. They inject failures at all 18 sector-write boundaries of
a two-block update and at both flush boundaries, corrupt metadata/data, reject
malformed references and unknown nonblank media, and mount a v1 document without
conversion. See the integration report for actual QEMU large-file/reboot results.

## Block I/O path

File system system calls are queued to a kernel worker thread (`kfs`) and the
caller sleeps; the worker runs the VFS with interrupts enabled behind a *sleeping*
mutex, so the disk wait no longer happens inside the trap with interrupts off.

* **Driver.** virtio-blk (legacy PCI transport) keeps up to eight requests in
  flight; each owns three descriptors, a 16-byte header, a status byte and a 4 KiB
  DMA buffer in one `DmaBuffer` arena (contiguous, page-aligned, explicit legacy
  32-bit bound, freed after an acknowledged reset). The driver claims its PCI
  function and I/O BAR exclusively before probing. A multi-block transfer submits up to eight 4 KiB requests and then
  waits for them in order. Writes copy straight from the caller's slice into the DMA
  buffer (no intermediate copy).
* **Completion.** The device interrupt handler acknowledges the device, reaps the
  used ring under the queue lock and wakes the sleeping thread after releasing it.
  Completion normally arrives as an **MSI-X message** to the boot CPU's local APIC
  (vector `0x50`, acknowledged at the APIC). The production driver also retains
  the firmware INTx line: a test-only `ioapic-intx-test` image forces legacy INTx
  and verifies it end to end through the IOAPIC (q35 GSI 23/vector `0x60`). If
  IOAPIC verification fails, the driver restores the PIIX PIRQ routes and verifies
  the legacy PIC fallback. A boot self-test reads one sector and logs whether an
  interrupt really arrived; if not, `/sys/storage` reports `io_irq_mode=polled`.
* **Waiting.** A waiter first spins up to 150 us on the used ring (the emulated
  device usually has the answer by then), then marks itself asleep *while still
  holding the queue lock* and yields. A completion after that point finds a sleeper
  to wake; one before it is seen by the re-check. A timed wake (10 ms, 1 ms when no
  interrupt works) re-reads the ring so a lost interrupt cannot hang the thread.
* **Failure.** A request with no completion after 10 s resets the device, rebuilds
  the queue and fails the waiters; the driver then repeats the whole transfer
  (read, write or flush) once. If the device does not reset it is marked dead and every later request fails
  with `EIO`. `cargo xtask disk-fault` builds a kernel that stops notifying the
  device after 500 writes to prove this path under the full scenario.
* **Before the scheduler runs** (the boot mount) and anywhere sleeping is not allowed,
  completion is polled against a wall-clock deadline.
* **Statistics** (`/sys/storage`): requests, mean and slowest latency, interrupt
  mode and count, completions by interrupt / spin / timed poll, sleeps, requests in
  flight now and at peak, timeouts and recoveries.

Limits: one virtio data queue, one CPU; the VFS lock is still one lock, so the
desktop thread's own file access (Files, Notes) waits behind a running worker
job; no request merging, reordering or caching; IOAPIC delivery is guest-verified
only on q35. AHCI/NVMe reads are guest-verified but are not mounted or used for
writes; see below.

## AHCI and NVMe read-only drivers (Phase 3)

`kernel/src/drivers/block.rs` is the common inventory and read-validation layer.
It records a logical unit's controller, driver, stable PCI address, capacity,
logical/physical sector size, read-only/flush capability and state. It provides
one bounded `validate_read` (non-zero, sector-aligned, overflow-checked and
within capacity) and one `inspect_head` path used by virtio-blk, AHCI and NVMe.
`/sys/block` exposes the registry. It is metadata and kernel diagnostics only;
userspace has no arbitrary block/DMA interface.

### AHCI

`kernel/src/drivers/ahci.rs` finds AHCI by PCI class/programming interface rather
than a fixed QEMU address, claims the function and BAR5, maps ABAR, enables bus
mastering, resets the HBA and starts the first implemented port with an active
SATA link. It builds an owned 3-page DMA arena containing the command list,
received-FIS area, command table/PRDT and one 4 KiB data buffer. It issues ATA
IDENTIFY, parses capacity and sector sizes, then supports sector-aligned reads
via READ DMA EXT with bounded polling, timeout detection, port stop and a
COMRESET/restart recovery. Invalid LBAs, unaligned lengths and requests past
capacity are rejected before a command is issued. Writes and flush return
`Unsupported`; no ATAPI, port multiplier or 4 KiB-LBA device is guessed at.
IDENTIFY word 106 bit 12 (a logical sector larger than 256 words) is rejected
as `Unsupported`; the physical size is taken from word 106 only when the word
is valid and reports multiple logical sectors per physical sector.

`q35-ahci-read` attaches a disposable 1 MiB SATA image with fixed markers at
LBA 0 and LBA 34 and a valid protective MBR + GPT/ESP. The guest logs
`sector0=true sector1=true repeat_reads=3 repeat_ok=true invalid_lba_rejected=true
unaligned_rejected=true`, and the installer reports `partition_table=gpt` and
`esp_partitions=1`. Twenty-seven hardware checks pass for the variant. Completion
is **polling**, not interrupt-driven, and the driver is not attached to `/home`.

### NVMe

`kernel/src/drivers/nvme.rs` finds class `01:08`, claims BAR0, maps the register
window, waits for CSTS.RDY to clear, programs AQA/ASQ/ACQ, sets CSS/MPS/IOSQES/
IOCQES and enables the controller. It allocates admin and I/O submission and
completion queues plus a PRP1 data page in one owned 8-page legacy DMA arena.
It creates one I/O completion and submission queue with admin commands, issues
Identify Controller and Identify Namespace 1, validates the LBA format, and
supports READ commands with phase-tagged polling completion. Its timeout is
derived from CAP.TO (bounded to at least 2 seconds). It supports one namespace,
512-byte LBAs, no PRP lists, no writes, flush, format or firmware operations.
Identify Namespace reports the logical LBA format but not a separate physical
sector size, so `/sys/block` records `physical_sector=0` (unknown) rather than
assuming 512 bytes.

`q35-nvme-read` uses a separate disposable 1 MiB namespace with the same fixed
markers and GPT/ESP. It verifies real READ bytes, three repeated reads without a
controller reset, invalid/unaligned rejection, namespace capacity/LBA size, and
GPT/ESP discovery; all 27 checks pass. The controller is polled, not interrupted.

### Phase 4 reliability findings

The Phase 4 hardware rerun kept both drivers read-only and revalidated repeated
reads, invalid and unaligned rejection, GPT/ESP discovery and the absence of a
write/flush command. The AHCI recovery path still stops the port and attempts a
COMRESET/restart on timeout; the NVMe path still checks completion phase and
command IDs and bounds its wait from CAP.TO. A failed or malformed request
returns an error rather than the fixture's marker bytes. Timeout injection is
available only for virtio-blk (`cargo xtask disk-fault`); QEMU has no
AHCI/NVMe fault-injection fixture in this tree, so controller reset recovery
for those two drivers remains **PARTIAL**, not guest-verified as a fault path.
No DMA arena is freed until the device has been stopped, and an unquiesced
controller deliberately leaks its arena rather than allowing DMA into freed
memory. Interrupt completion, writes and flush remain **NOT IMPLEMENTED**.

`pci::probe_storage_controllers` remains as a non-writing capability inventory
(`capability probe only`) for diagnostics. It is no longer the only AHCI/NVMe
code path, and it never writes controller state.

### Storage safety

The AHCI/NVMe tests only issue reads. Controller-register writes are limited to
initialization/recovery; no format, sanitize, firmware or write command exists in
either driver. Fixtures are QEMU raw image files, never host block devices.
DMA arenas are page-aligned, contiguous and below 4 GiB; a timeout tries to stop
the port/controller before dropping the arena, and leaks it if the device cannot
be quiesced. No IOMMU isolation is claimed.
