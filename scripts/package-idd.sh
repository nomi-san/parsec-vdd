#!/usr/bin/env bash
# Package parsec-idd, the display driver, for installation: the library built
# in release, its setup information stamped with a version, and the catalogue,
# in target/idd-package.
#
#   scripts/package-idd.sh [THUMBPRINT]
#
# THUMBPRINT names the certificate of this account's store to sign the library
# and the catalogue with: in development scripts/idd-test-cert.ps1's. Without
# one the package is left unsigned, for a signature made elsewhere: the library
# and the catalogue, in either order, as the catalogue holds the library's
# digest without its signature.
#
# Needs Python, the driver kit (fetched here) and the Windows SDK's signtool.

set -euo pipefail

# The native tools' switches start with a slash: no path conversion.
export MSYS2_ARG_CONV_EXCL='*'
thumbprint="${1:-}"
root="$(cd "$(dirname "$0")/.." && pwd -W)"
py=python
command -v python > /dev/null || py=python3

# Through the script: it checks what it fetched, and says where it is.
kit="$(cygpath -m "$("$py" "$root/scripts/fetch-wdk.py")")/c"
sdk="$(cygpath -m "${WindowsSdkDir:-C:/Program Files (x86)/Windows Kits/10/}")/bin"
signtool="$(ls -d "$sdk"/10.*/x64/signtool.exe 2> /dev/null | sort -V | tail -1)"
stampinf="$kit/bin/10.0.26100.0/x64/stampinf.exe"
inf2cat="$kit/bin/10.0.26100.0/x86/Inf2Cat.exe"
infverif="$kit/tools/10.0.26100.0/x64/infverif.exe"
for tool in "$stampinf" "$inf2cat" "$infverif" ${thumbprint:+"${signtool:-signtool.exe}"}; do
    [ -f "$tool" ] || { echo "missing $tool" >&2; exit 1; }
done
out="$root/target/idd-package"
# The kit's tools read a path with forward slashes as a relative one.
win() { cygpath -w "$1"; }

# With the C runtime inside: a fresh Windows has none for the driver host to
# load. In a folder of its own, as the flag would rebuild everything else.
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static" \
    cargo build --manifest-path "$root/Cargo.toml" -p parsec-idd-driver --release \
    --locked --target-dir "$root/target/idd"
library="$root/target/idd/release/parsec_idd.dll"
if grep -a -q -i 'vcruntime' "$library"; then
    echo "the driver still needs the C runtime's library" >&2
    exit 1
fi

rm -rf "$out"
mkdir -p "$out"
cp "$library" "$root/crates/idd/parsec-idd.inf" "$out/"

# The version is the time of the driver's last change: the last commit that
# touched what it is built from. So it grows only when the driver does, and a
# setup can leave an installed driver of the same version alone. With
# uncommitted changes there, it is the packaging time, so a local build still
# replaces the installed one. Dated in UTC as the version is: stampinf's own
# date is the local one, which can be a day ahead, and infverif refuses a date
# still to come.
inputs=(crates/idd crates/idd-proto crates/core Cargo.toml Cargo.lock .cargo
    rust-toolchain.toml scripts/package-idd.sh)
if ! git -C "$root" rev-parse --git-dir > /dev/null 2>&1; then
    echo "not a git checkout: the driver's version is the packaging time" >&2
    changed="$(date -u +%s)"
elif [ "$(git -C "$root" rev-parse --is-shallow-repository)" = true ]; then
    echo "a shallow clone can't say when the driver last changed: fetch its history" >&2
    exit 1
elif [ -n "$(git -C "$root" status --porcelain -- "${inputs[@]}")" ]; then
    echo "the driver has uncommitted changes: its version is the packaging time" >&2
    changed="$(date -u +%s)"
else
    changed="$(git -C "$root" log -1 --format=%ct -- "${inputs[@]}")"
fi
major="$(sed -n 's/^version = "\([0-9]*\.[0-9]*\).*/\1/p' "$root/Cargo.toml" | head -1)"
version="$major.$(date -u -d "@$changed" +%y%j).$((10#$(date -u -d "@$changed" +%H%M)))"
"$stampinf" -f "$(win "$out/parsec-idd.inf")" -a amd64 -d "$(date -u -d "@$changed" +%m/%d/%Y)" \
    -v "$version" -u 2.25.0
"$infverif" /v "$(win "$out/parsec-idd.inf")"

sign() {
    [ -n "$thumbprint" ] || return 0
    "$signtool" sign /q /fd SHA256 /s My /sha1 "$thumbprint" "$(win "$1")"
}
sign "$out/parsec_idd.dll"
"$inf2cat" /driver:"$(win "$out")" /os:10_RS5_X64,ServerRS5_X64,10_19H1_X64,10_VB_X64,10_CO_X64,10_NI_X64,10_GE_X64
sign "$out/parsec-idd.cat"
if [ -n "$thumbprint" ]; then
    "$signtool" verify /q /pa /c "$(win "$out/parsec-idd.cat")" "$(win "$out/parsec_idd.dll")" ||
        echo "signed, but this PC doesn't trust the certificate yet: scripts/idd-test-cert.ps1 -Trust"
fi
echo "packaged $version in $out${thumbprint:+, signed}"
