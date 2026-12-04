#!/bin/sh
# Stand-in archiver for `cargo check --target x86_64-pc-windows-msvc` on a Mac: with
# CC_x86_64_pc_windows_msvc=/usr/bin/true the C code (bundled SQLite, ring) is not compiled,
# and this creates the empty archive file cc-rs expects. Our own Rust is still fully checked.
for a in "$@"; do
  case "$a" in
    -out:*|-OUT:*|/out:*|/OUT:*) out="${a#*:}" ;;
    *.a|*.lib) out="$a" ;;
  esac
done
[ -n "$out" ] && : > "$out"
exit 0
