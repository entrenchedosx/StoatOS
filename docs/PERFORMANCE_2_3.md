# Performance measurements, release 2.3

Produced by `cargo xtask perf` (add `--tcg` to force software emulation). Debug build, 512 MiB RAM, 1280x800,
128 MiB data disk, a 183 KiB package. Times are milliseconds unless marked. Each row lists its sample count; a
distribution is shown as min / median / p95 / max.

**What these numbers are.** They were taken in QEMU on one Windows machine. "Guest clock" values are differences between
the kernel time stamps of two lines the guest itself logged. "Host clock" values are wall-clock time measured by the
test harness and include QMP and 5 ms polling overhead; they are used only where the guest logs no start line (boot,
key presses). The default accelerator ("auto") prefers Windows Hypervisor Platform and falls back to TCG; the four- to
ten-fold difference to the forced-TCG run indicates hardware acceleration was used, but the harness does not record
which one it got. **None of this is real-hardware performance and none is extrapolated to it.**

| Measurement | auto (accelerated) | forced TCG |
| --- | --- | --- |
| Cold boot to "desktop ready", host clock incl. QEMU start (n=3) | 3059 / 3059 / 3168 / 3168 | 3965 / 3969 / 3970 / 3970 |
| Cold boot to "desktop ready", guest clock (n=3) | 305 / 321 / 373 / 373 | 822 / 827 / 873 / 873 |
| Launch `open notes`, Terminal command to window (n=5) | 21 / 23 / 27 / 27 | 81 / 85 / 87 / 87 |
| Launch `open files` (n=5) | 30 / 34 / 37 / 37 | 93 / 100 / 102 / 102 |
| Launch `open calculator` (n=5) | 17 / 21 / 24 / 24 | 47 / 85 / 86 / 86 |
| Launch `open help` (n=5) | 25 / 29 / 34 / 34 | 49 / 86 / 89 / 89 |
| Launch `open settings` (n=5) | 15 / 23 / 27 / 27 | 47 / 97 / 103 / 103 |
| Launch `open processes` (n=5) | 19 / 23 / 32 / 32 | 90 / 95 / 101 / 101 |
| Install of a 183 KiB package, `--update` (n=5) | 83 / 92 / 108 / 108 | 117 / 125 / 138 / 138 |
| Alt+Tab, key over QMP to switcher logged, **host clock** (n=10) | 36 / 38 / 39 / 39 | 37 / 87 / 99 / 99 |
| Frame composition, mean per 2 s window as logged by the desktop, us (n=84 / 88) | 2492 / 4016 / 8161 / 10631 | 9339 / 25779 / 58570 / 81045 |
| Frame composition, worst frame per 2 s window, us | 4258 / 9886 / 16087 / 51925 | 26349 / 58039 / 95328 / 231174 |

**Private memory returned when each application exits** (frames x 4 KiB, identical in all five samples):
Notes 536 KiB, Files 592 KiB, Calculator 372 KiB, Help 360 KiB, Settings 480 KiB, Processes 452 KiB. This is the
kernel's own `freed_frames` count at reap time, so it is private memory, not shared or kernel-side memory.

**Not measured** (the guest logs no start and end for them): Terminal scroll latency, file navigation latency, Notes
typing latency. No figure is claimed for them.

**Boot payload and RAM.** See `docs/DESKTOP_2_3.md`: the base OS boots at 128 MiB and the installed SDK example apps are
not in the boot payload (they are installed on demand and each links only its own code).
