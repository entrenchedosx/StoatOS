# stoat-fuzz

A deterministic, PNG-aware mutation fuzzer for StoatOS. It parses a PNG seed's
signature and chunk table, applies one documented mutation selected by a numeric
seed, and writes the result for a validator such as `pngcheck`. The same input
and seed always produce byte-identical output, so a failing case is
reproducible.

This is an original implementation for StoatOS. Radamsa and AFL are credited as
inspirations for mutation-based testing practice; no source from either project
is copied, and no Owl Lisp, POSIX clock, `mknod`, fcntl lock or tty runtime is
needed.

## Use

```text
stoat-fuzz --seed good.png --out mutant.png
stoat-fuzz --seed good.png --out mutant.png --seed-number 42 --strategy crc
pngcheck mutant.png
```

Installed as `/home/stoat/Applications/stoat-fuzz/bin/stoat-fuzz`. The
`stoat-` prefix is reserved for desktop names in the Terminal, so invoke the
installed path.

Strategies:

| Strategy | Mutation |
| --- | --- |
| `crc` (default) | Flip one bit in the IDAT chunk CRC |
| `data` | Flip one byte in the IDAT compressed data |
| `length` | Increase the IDAT chunk length field by one |
| `truncate` | Cut the file inside IDAT data |

`--seed-number N` selects the mutation position and bit; it defaults to 1. The
output line reports the strategy, seed, path and byte count.

## Security model

The fuzzer reads one file and writes one file; it needs no capabilities and does
not execute the target, fork, or inspect crashes. The user runs the validator
separately (`pngcheck` is packaged in this collection), so the mutated data is
never interpreted by `stoat-fuzz` itself.

## Deliberate limits

- PNG only. The parser requires the eight-byte signature, walks the chunk table
  with bounds checks, and requires a non-empty IDAT chunk.
- One mutation per invocation, with no coverage feedback, corpus scheduling,
  parallel workers, crash triage or minimisation.
- A mutation is intended to be malformed, but a target that accepts the result
  is a finding for the target, not a guarantee about the fuzzer.
- It does not report a target's exit status; that belongs to the command that
  runs the validator.
