# Audio

StoatOS has a working audio output path: an emulated Intel 82801AA AC'97 codec
is found through PCI, the kernel programs its bus-master engine, a system mixer
sits between applications and the device, and native Ring 3 programs play
samples through it. `cargo xtask audiotest` proves the whole path by recording
the codec's output to a WAV file and measuring the tone in it.

Status: **WORKING and GUEST-VERIFIED** on QEMU (AC'97 + `-audiodev wav`).
Recording (input) is **NOT IMPLEMENTED**. Physical hardware is **UNTESTED**.

## The path

```
Ring 3 program ──AUDIO_WRITE(121)──▶ kernel mixer ring (128 KiB)
                                         │  gain + mute applied here
                                     timer tick
                                         ▼
                             AC'97 bus-master descriptors (32 × 2 KiB)
                                         │
                                    emulated codec ──▶ host audio backend
```

| Piece | Source |
| --- | --- |
| Codec driver, DMA ring, tick refill | `kernel/src/drivers/ac97.rs` |
| System mixer, gain and mute, counters | `kernel/src/audio/mod.rs` |
| ABI 1.16 calls 120–122 | `kernel/src/process.rs`, `crates/stoat-protocol/src/abi.rs` |
| C interface | `userland/libc/include/stoat/audio.h`, `userland/libc/src/audio.c` |
| Native program | `userland/programs/tone.c` |
| Panel control | `kernel/src/desktop/taskbar.rs` (`TaskbarHit::Volume`) |
| Verification | `cargo xtask audiotest` (`xtask/src/audiotest.rs`) |

## Format

One format everywhere: **48 000 Hz, two channels, interleaved signed 16-bit**.
That is the format the emulated codec opens its PCM-out voice at, and it is the
format the mixer and the ABI accept, so no resampling happens anywhere in the
guest. A device that only offers another rate would need a converter that does
not exist; the driver refuses rather than pretending.

## The mixer

- A fixed 128 KiB ring (32 768 frames, 682 ms) in kernel memory. No allocation
  happens on the audio path, so it is safe from the timer tick.
- `AUDIO_WRITE` copies what fits and returns a **short count** when the ring is
  full. Nothing blocks in the kernel; a player waits and writes the rest.
- Gain (0–100 %) and mute are applied when a chunk is pulled for the device,
  once per sample. That makes the control effective for every device and every
  recording, rather than depending on codec registers.
- The counters (`played_frames`, `starved_frames`, `queued_frames`) are what
  `/sys/audio` prints and what `AUDIO_INFO` returns.

## The driver

Probe: bus 0 slot/function scan for `8086:2415`, then the function and both I/O
BARs are claimed through the PCI registry, I/O space and bus mastering are
enabled, the codec is reset, and **master and PCM-out volume are written to
0 dB** — AC'97 powers up with its master output muted (`0x8000`), which is the
classic silent-driver bug, so this is done explicitly and the read-back is
logged.

The engine is driven by a 32-entry buffer descriptor list at the start of a
single physically contiguous, page-aligned DMA arena (`DmaBuffer`, below the
32-bit legacy limit). Each descriptor points at a 2 KiB chunk (512 frames,
10.7 ms) and carries "interrupt on completion"; the last one carries "buffer
underrun policy" and is the end of the ring. Because 32 chunks are exactly the
mixer ring, a full mixer always fills the window, so playback never starts by
padding silence.

`PO_CR` is written with `RPBM` to start and `0` to stop; `PO_LVI` carries the
last valid descriptor and is also the documented resume path for a halted
engine. The current index (`PO_CIV`) is polled from the **timer tick**: chunks
strictly behind the play head are refilled, then the last valid index moves
forward. The work per tick is one port read, plus a 2 KiB copy when a chunk has
finished. After 64 consecutive empty chunks (about 0.7 s) the engine is stopped
instead of playing silence for the rest of the session.

Failure handling: status bits are write-one-to-clear and are cleared each tick;
a FIFO error is counted and logged; a halted engine is counted as a restart and
refilled. All of it is visible in `/sys/audio`.

## ABI 1.16

| Call | Number | Arguments | Result |
| --- | ---: | --- | --- |
| `AUDIO_INFO` | 120 | pointer to a 32-byte record, its length | 32, or `EINVAL`/`ENODEV` |
| `AUDIO_WRITE` | 121 | samples, bytes (multiple of 4, ≤ 16 KiB) | bytes accepted (may be short), or `ENODEV`/`EINVAL` |
| `AUDIO_CONTROL` | 122 | volume 0–100 or `-1`, mute 0/1 or `-1` | `volume \| mute << 8`, or `ENODEV`/`EINVAL` |

The record `AUDIO_INFO` fills is `struct stoat_audio_info`: `present`, `rate`,
`channels`, `volume`, `muted`, `queued_frames`, `played_frames`,
`starved_frames`, all little-endian `u32`. The C header and the Rust constants
are checked against each other by the existing `stoat-protocol` host test.

## Panel control

Where a sound device exists, the panel shows an output indicator to the left of
the clock: three bars that fill with the gain and the percentage (or `mute`).
Clicking it steps the gain 100 → 66 → 33 → 0 → 100 and posts a notification
saying what changed; the tooltip reports the current state. **Where there is no
sound device the control is not drawn and not hit-tested**, so every image
without audio keeps exactly the panel it had.

## Verification

`cargo xtask audiotest --tcg --mem 512` boots an image containing `tone` as its
startup program, with `-audiodev wav,out.frequency=48000,out.channels=2,out.format=s16`
and `-device AC97`. The guest program generates one second of 440 Hz at 70 %
volume and writes it through the ABI; QEMU records the codec's output; the
harness then parses the WAV and checks amplitude and frequency from the samples.

The gate checks the codec, mixer, engine, output format, frame count,
continuity, recorded amplitude and the requested 440 Hz tone:

```
[PASS] guest found an AC'97 codec            codec 0x83847600
[PASS] codec unmuted and programmed          master volume 0x0000
[PASS] bus-master engine started             32 descriptors of 2048 bytes
[PASS] dock/panel audio indicator present
[PASS] userspace program saw the device      tone: device 48000 Hz 2 ch, volume 70%
[PASS] tone program finished                 48000 frames
[PASS] tone generated a full second
[PASS] device consumed and queued every frame  36864 played, 15744 queued
[PASS] no sustained underrun                 4608 frames of silence (9.6 %)
[PASS] engine did not stall
[PASS] no FIFO errors
[PASS] recording is 48 kHz S16 stereo
[PASS] recording holds the played frames     68715 frames
[PASS] recorded signal has real amplitude    rms 4019
[PASS] recorded signal is the requested 440 Hz  437.5 Hz
```

The measured 437.5 Hz is the zero-crossing resolution of a 200 ms window, not a
detuning: 176 crossings per 200 ms is 440 Hz, and one crossing either way moves
the estimate by 2.5 Hz.

Reproduce by hand:

```
cargo xtask audiotest --tcg --mem 512
# in an interactive image with the codec attached:
tone 2 660          # two seconds at 660 Hz
cat /sys/audio      # mixer state and driver counters
```

## Limits, stated plainly

- **Output only.** There is no capture path: `AUDIO_INFO` reports output, and no
  input stream is opened.
- **One device.** The first AC'97 function on bus 0 is used; there is no HDMI
  codec, HDA, USB audio or virtio-snd support. virtio-snd was rejected because
  QEMU's `wav` backend is output-only and the device insists on opening an input
  stream, so it cannot be verified in this environment at all.
- **48 kHz fixed.** No resampling, no format negotiation.
- **Real hardware is untested.** The extended-rate registers are written
  directly at the AC'97 extended index, which is what the emulated codec
  accepts; a physical codec is normally programmed through the two-step
  `EAMC`/`EAD` protocol instead.
- **One writer at a time is not enforced.** Several processes may write and
  their frames interleave; there is no per-process stream or rate negotiation.
- **Latency is the window, not the device.** Up to about a second of audio can be
  queued: 341 ms in the codec's descriptors plus 682 ms in the mixer ring.
- **No volume curve.** The gain is a straight percentage of full scale.
