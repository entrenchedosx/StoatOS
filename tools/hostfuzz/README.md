# hostfuzz

Deterministic host-side fuzzing for every TigerOS parser that can receive
untrusted bytes. This is the gate-runnable companion to `fuzz/`: it needs only
stable Rust, so `cargo xtask adversarial` can execute it on every change.

```
cargo run --release --manifest-path tools/hostfuzz/Cargo.toml -- --rounds 20000
```

Targets:

| Target | Production code |
| --- | --- |
| HTML / CSS / cascade / layout / inline SVG | `kernel/src/apps/browser/{html,css,layout,svg}.rs` (the same source compiled into `/bin/tiger-browser.elf`) |
| PNG decode | `kernel/src/apps/browser/image.rs` |
| URL and HTTP/1.1 response parser | `kernel/src/apps/browser/{url,http}.rs` |
| SpiderMonkey bridge protocol | `kernel/src/apps/browser/js.rs` |
| DNS response/question parser | `kernel/src/net/dns.rs` |
| ELF, tar, `.tapp`, package icon | `crates/tiger-{elf,vfs,pkg}` |
| COWFS and snapshot metadata | `crates/tiger-vfs` with checksum-valid mutations |

`HOSTFUZZ_TRACE=1` writes the current input of each phase to
`build/hostfuzz-current/`; that is how the SVG close-path hang was minimised to
`corpus/svg-close-hang.html`.

A panic or a non-progressing parser is a failure. Panics are written to
`build/hostfuzz-crashes/` with a `--replay` command; hangs are caught by the
gate's wall-clock timeout and should be reduced into `corpus/` with a permanent
unit test. The spider protocol already has a 20,000-line hostile-input unit test
in `js::tests::protocol_parser_survives_hostile_lines`.

## Coverage-guided runs

`fuzz/` contains libFuzzer targets for the same entry points. They require a
nightly toolchain and `cargo install cargo-fuzz`; this machine has stable only,
so those runs are documented rather than claimed:

```
cargo +nightly fuzz run browser_html
cargo +nightly fuzz run png
cargo +nightly fuzz run binary
```

The deterministic harness is the continuous gate; the libFuzzer targets are for
longer local campaigns and corpus minimisation with `cargo fuzz tmin`.
