#!/usr/bin/env python
"""Generate a C++ header from XPIDL with Mozilla's own emitter.

Mozilla's build system normally generates these headers through
`python/mozbuild/mozbuild/action/xpidl-process.py`. This driver calls the same
`print_header` implementation from `xpcom/idl-parser/xpidl/header.py` with an
explicit include path, so a component slice can be built outside a full Gecko
configure without inventing header content.

Usage:
    gen_xpidl_header.py --srcdir <gecko> --outdir <dir> [-I <idl-dir>]... <idl>...

The IDL parser needs the `ply` module from Mozilla's build virtualenv.
"""

import argparse
import os
import sys


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--srcdir", required=True)
    parser.add_argument("--outdir", required=True)
    parser.add_argument("-I", "--include", action="append", default=[])
    parser.add_argument("idls", nargs="+")
    args = parser.parse_args(argv)

    srcdir = os.path.abspath(args.srcdir)
    sys.path.insert(0, os.path.join(srcdir, "xpcom", "idl-parser"))

    from xpidl.header import print_header
    from xpidl.xpidl import IDLParser

    os.makedirs(args.outdir, exist_ok=True)
    include_paths = [os.path.abspath(path) for path in args.include]
    for idl_path in args.idls:
        idl_path = os.path.abspath(idl_path)
        include_paths.append(os.path.dirname(idl_path))
        with open(idl_path, encoding="utf-8") as handle:
            idl = IDLParser().parse(handle.read(), filename=idl_path)
        idl.resolve(include_paths, IDLParser(), {})
        stem = os.path.splitext(os.path.basename(idl_path))[0]
        output = os.path.join(args.outdir, stem + ".h")
        relpath = os.path.relpath(os.path.dirname(idl_path), srcdir).replace("\\", "/")
        with open(output, "w", encoding="utf-8", newline="\n") as handle:
            print_header(idl, handle, idl_path, relpath)
        print("generated {}".format(output))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
