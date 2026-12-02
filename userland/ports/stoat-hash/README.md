# stoat-hash

SHA-256 and SHA-512 digests plus manifest verification for StoatOS. This is an
independent implementation of FIPS 180-4 written for this system. The command
line follows the everyday `sha256sum`/`sha512sum` convention (digest, two
spaces, filename); GNU coreutils is credited as interface inspiration, not as a
source copied here.

## Use

```text
stoat-hash FILE...                         # SHA-256 lines
stoat-hash -a sha512 FILE...               # SHA-512 lines
stoat-hash FILE... > files.sha256          # generate a manifest
stoat-hash -c files.sha256                 # verify every entry
stoat-hash --compare first.bin second.bin  # MATCH or MISMATCH
```

Installed as `/home/stoat/Applications/stoat-hash/bin/stoat-hash`. The
`stoat-` prefix is reserved for desktop names in the Terminal, so invoke the
installed path or use `info stoat-hash`/`apps`.

A manifest is one line per file:

```text
c03905fcdab297513a620ec81ed46ca44ddb62d41cbbd83eb4a5a3592be26a69  /usr/share/security/hashme.txt
```

The check reads each named file, prints `<path>: OK` or
`<path>: FAILED (expected …, got …)`, and exits 1 if any digest differs or a
file cannot be read. The mismatch line carries both digests on stdout, so a
single captured line is enough to identify the change; stderr repeats the detail
and ends with `stoat-hash: WARNING: N computed checksum(s) did NOT match`.
Empty manifests and malformed lines are rejected with exit status 2.

`--compare` computes both files and prints `MATCH  <digest>` or
`MISMATCH  <first>  <second>`; it exits 0 or 1 respectively. It is useful for
reproducibility checks, such as comparing two fuzzer outputs.

## Security model

The tool is read-only and needs no capabilities: it opens the named files and
writes nothing except stdout/stderr. Digests detect accidental corruption and
changes made without the manifest; they are not signatures, so anyone who can
rewrite both a file and its manifest can make the check pass. Use a signed
package, a signed catalogue or a separately trusted digest when authenticity
matters.

## Deliberate limits

- SHA-256 and SHA-512 only; no SHA-1, MD5, keyed MACs, signatures or recursive
  directory walking.
- Manifest paths are single lines; a filename containing a newline cannot be
  represented.
- The parser accepts the standard digest + space(s) + path form and a `*`
  binary marker. It does not implement coreutils' backslash-escaped names.
- A digest proves equality with the recorded bytes, not that the bytes are safe.
