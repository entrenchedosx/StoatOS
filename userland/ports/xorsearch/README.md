# XORSearch (StoatOS port)

**Upstream:** [XORSearch 1.11.4](https://blog.didierstevens.com/programs/xorsearch/) by Didier Stevens,
public domain.

XORSearch searches a file for a string encoded with a single-byte XOR (0-255),
ROL (1-7), ROT (1-25), SHIFT (1-7) or ADD key, or for an embedded PE file. It also
prints every printable string it can decode (`-S`), which is useful on a dropper
whose configuration is not plain text.

The 1.11.4 archive is a ZIP that carries one C file, its compiled builds and a
shellcode rule set. The ZIP is not a convenient pinned build input (it has no
release checksum and needs a ZIP reader on the host), so this directory keeps the
two source files that matter, byte for byte:

| File | Source | SHA-256 as shipped |
| --- | --- | --- |
| `XORSearch.c` | `XORSearch_V1_11_4.zip` | `fb751361133be70300f8d97eda55a2e93cadeea43426a0eb92e535445bcc4c8d` |
| `rules.txt` | `XORSearch_V1_11_4.zip` | `27b29a1e31846de19425f3130e5b3bc4a719c0d62bb5f54008ef6428f2a5a1a3` |

`rules.txt` ships with CRLF line endings. This repository stores text with LF,
so the committed file hashes to
`03dd08daca05814b7517edce105e3d9c3e6a162e6a99e8b0f33d7e6cd43c2bae`; its
content is unchanged.

The archive itself is pinned by SHA-256
`bf20a1d76aad83fc3aabedc6ddc7f96b655dc94bec3fa276a50af6046ebb554c`.

## Build adaptation

The source includes `<unistd.h>` only under the platform switches its own
Makefile sets, so the StoatOS build force-includes that header (`-include
unistd.h`) and defines `VERSION`. No source line is changed. `cargo xtask
secsuite` builds and signs the package.

## Use

```text
xorsearch sample.bin "http://"
xorsearch -S sample.bin
xorsearch -p sample.jpg
```

Exit status is 0 when a match was found, 1 when nothing matched and 255 on an
error, which makes it usable in a script.
