# ENT — entropy and statistical analysis (upstream port)

This directory is **unmodified upstream source**. It is not StoatOS code and is
not covered by the repository's MIT licence; it carries its own public-domain
status (below).

| | |
| --- | --- |
| Upstream | ENT 1.0, John "Random" Walker, Fourmilab |
| Page | <https://www.fourmilab.ch/random/> |
| Download | <https://www.fourmilab.ch/random/random.zip> |
| Source date | 28 January 2008 (`UPDATE "January 28th, 2008"`) |
| Retrieved | 21 November 2026 |
| Files | `ent.c`, `chisq.c`, `iso8859.c`, `iso8859.h`, `randtest.c`, `randtest.h`, `ent.html` |

SHA-256 of the files as retrieved:

```text
f8fe5403bfe89f5dd4bed82ffe16dcf1ed975367b9d85c61171f2f4fd22a8f06  ent.c
015a8889ce4efe8abe9fac8c2c5e10d54ef1eabbad0fc6c14d228806736b80bc  chisq.c
ad58ac847d17f3db934879110ece5296acd3b6f52ec4dcde898df1ea409e6c7a  iso8859.c
88141ce4e59cf6849765e1bcaf041a529a138a794d56a6ff961674ad405879f6  iso8859.h
b0472a9ebd4d6bcece6ffbf685ac5eabca6fc7ac549ac09c590ad5066f9df284  randtest.c
2babfcd7badbf7ae495d592ae516d4cf602f10e4c2d2831b33cd27b4eaf573d0  randtest.h
c83d5a61e5dd2b1182d294c3d630b7f606f700fddc38a62335c02a275a003cf3  ent.html
```

## Licence

From the upstream distribution: "The code in this directory is in the public
domain." ENT is distributed without warranty. `ent.html` is the upstream
documentation and is included in the installed package as `share/ENT.html`.

## Why this tool

ENT computes the byte entropy, chi-square statistic, arithmetic mean, Monte
Carlo value of pi and serial correlation of a file. It is used in malware
triage and digital forensics to recognise packed, compressed or encrypted
payloads (high entropy) and to test random number generators.

It is **not** a pattern matcher: it does not replace YARA. The Phase 35 audit of
YARA is recorded in `docs/SECURITY_PHASE35.md`; ENT is the first tool of the
StoatOS Security collection because its real upstream source builds against the
existing StoatOS C runtime without a new dependency.

## How StoatOS builds it

`cargo xtask security` compiles these files with the StoatOS C toolchain
(`clang --target=x86_64-unknown-none-elf`, `userland/linker.ld`, the StoatOS
libc/libm archive), links a static ELF, signs a `.sapp` containing `bin/ent`,
and installs and runs it in a guest. Nothing is patched: if upstream changes,
the port changes.
