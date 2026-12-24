#!/usr/bin/env bash
# Package a release build for Linux, into target/packages:
#
#   scripts/package-linux.sh tar     a folder to run from anywhere, .tar.gz
#   scripts/package-linux.sh deb     for Debian and Ubuntu; needs dpkg-deb
#   scripts/package-linux.sh arch    for Arch and those based on it; needs
#                                    makepkg, which refuses to run as root.
#                                    Ubuntu has it too, and it needs pacman
#                                    and bsdtar there, from libarchive-tools
#   scripts/package-linux.sh rpm     for openSUSE and Fedora; needs rpmbuild,
#                                    which is in Ubuntu's rpm
#
# or several of them. The programs are target/release's, or those in $FROM.
# They link nothing but the C library, so all have the same ones: built on the
# oldest system they are to run on. They go in without their symbols, a fifth
# of their size.

set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

id=io.github.nomi_san.ParsecDisplay
name=parsec-display
about='Virtual displays for KDE Plasma, GNOME and Hyprland'
home='https://github.com/nomi-san/parsec-vdd'
from="${FROM:-target/release}"
to="$root/target/packages"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
# As old as the change they were built from, so the same build packs the same.
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || date +%s)}"
export SOURCE_DATE_EPOCH

# The same folder each time: an Arch package names the one it was made in.
own="$root/target/packaging"
trap 'rm -rf "$own"' EXIT
rm -rf "$own"
umask 022
mkdir -p "$own" "$to"

# What a package installs, below $1.
stage() {
    local share="$1/usr/share"
    install -Dsm755 "$from/ParsecDisplay" "$from/vdd" -t "$1/usr/bin"
    install -Dm644 "setup/linux/$name.service" -t "$1/usr/lib/systemd/user"
    # What GNOME calls virtual displays. Systems have udev take such a file up by
    # themselves whenever a package brings one.
    install -Dm644 "setup/linux/60-$name.hwdb" -t "$1/usr/lib/udev/hwdb.d"
    install -Dm644 "setup/linux/$id.desktop" "setup/linux/$id.vdd.desktop" -t "$share/applications"
    python3 setup/linux/icons.py crates/app/assets/icon.ico "$share/icons/hicolor" "$id"
    local type=stable date
    date="$(date -u -d "@$SOURCE_DATE_EPOCH" +%F)"
    case "$version" in *-*) type=development ;; esac
    mkdir -p "$share/metainfo"
    sed "s/@VERSION@/${version/-/\~}/; s/@DATE@/$date/; s/@TYPE@/$type/" \
        "setup/linux/$id.metainfo.xml" > "$share/metainfo/$id.metainfo.xml"
}

package_tar() {
    local folder="ParsecDisplay-v$version-linux-x86_64"
    install -Dsm755 "$from/ParsecDisplay" "$from/vdd" -t "$own/$folder"
    install -m644 LICENSE "$own/$folder/LICENSE.txt"
    tar -C "$own" --sort=name --owner=0 --group=0 --numeric-owner \
        --mtime="@$SOURCE_DATE_EPOCH" -c "$folder" | gzip -9n > "$to/$folder.tar.gz"
    echo "$to/$folder.tar.gz"
}

package_deb() {
    local tree="$own/deb" file="$to/ParsecDisplay-v$version-amd64.deb"
    stage "$tree"
    {
        printf 'Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n'
        printf 'Upstream-Name: ParsecDisplay\nSource: %s\n\nFiles: *\n' "$home"
        sed -n 's/^Copyright (c) /Copyright: /p' LICENSE
        printf 'License: MIT\n'
        # Its text, after the title and the copyright.
        sed '1,/^Copyright/d; /./,$!d; s/^$/./; s/^/ /' LICENSE
    } > "$own/copyright"
    install -Dm644 "$own/copyright" "$tree/usr/share/doc/$name/copyright"
    mkdir "$tree/DEBIAN"
    (cd "$tree" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
    # A pre-release sorts before its release by the tilde. The libraries are
    # opened as the programs run, so no tool finds them: the window's, and
    # PipeWire's for screenshots on GNOME. fontconfig says which font to use.
    cat > "$tree/DEBIAN/control" <<CONTROL
Package: $name
Version: ${version/-/\~}
Architecture: amd64
Maintainer: nomi-san <nomi-san@users.noreply.github.com>
Installed-Size: $(du -sk --apparent-size "$tree/usr" | cut -f 1)
Depends: libc6 (>= $(glibc)), libgcc-s1, libegl1, libwayland-client0, libwayland-egl1, libxkbcommon0, fontconfig
Recommends: xdg-utils, curl | wget, libpipewire-0.3-0t64 | libpipewire-0.3-0
Section: utils
Priority: optional
Homepage: $home
Description: $about
 ParsecDisplay adds virtual displays to the desktop: monitors that exist
 only in software, at the resolution and refresh rate you need, to stream
 to another device or to work without a monitor. It has a window, a tray
 icon and a command line, vdd.
 .
 It needs KDE Plasma 6.3, GNOME 50 or Hyprland 0.53, or later, on Wayland.
CONTROL
    dpkg-deb --root-owner-group -Zxz --build "$tree" "$file" > /dev/null
    echo "$file"
}

# The newest C library that either program asks for.
glibc() {
    grep -aoh 'GLIBC_[0-9.]*' "$from/ParsecDisplay" "$from/vdd" | sed 's/GLIBC_//' | sort -uV | tail -n 1
}

package_arch() {
    local file="$to/ParsecDisplay-v$version-x86_64.pkg.tar.zst"
    stage "$own/arch"
    install -Dm644 LICENSE -t "$own/arch/usr/share/licenses/$name"
    # vercmp takes 2.0.0beta.1 for older than 2.0.0, and no version has a dash.
    cat > "$own/PKGBUILD" <<PKGBUILD
# Maintainer: nomi-san <nomi-san@users.noreply.github.com>
pkgname=$name
pkgver=${version/-/}
pkgrel=1
pkgdesc='$about'
arch=(x86_64)
url='$home'
license=(MIT)
depends=('glibc>=$(glibc)' libgcc libglvnd libxkbcommon wayland fontconfig hicolor-icon-theme)
optdepends=('curl: checking for an update'
            'libpipewire: screenshots on GNOME'
            'xdg-utils: opening screenshots and links')
options=(!strip !debug)
package() {
    cp -a "$own/arch/usr" "\$pkgdir/"
}
PKGBUILD
    # As the system has it set, but as small as Arch's own.
    printf '%s\n' '. /etc/makepkg.conf' 'COMPRESSZST=(zstd -c -q --ultra -20 -)' > "$own/makepkg.conf"
    (
        cd "$own"
        CARCH=x86_64 PKGDEST="$own" PKGEXT=.pkg.tar.zst PACKAGER='nomi-san <nomi-san@users.noreply.github.com>' \
            makepkg --config "$own/makepkg.conf" --nodeps --noconfirm > makepkg.log 2>&1 || {
            cat makepkg.log >&2
            exit 1
        }
    )
    mv "$own/$name"-*.pkg.tar.zst "$file"
    echo "$file"
}

package_rpm() {
    local tree="$own/rpm" file="$to/ParsecDisplay-v$version-x86_64.rpm"
    stage "$tree"
    install -Dm644 LICENSE -t "$tree/usr/share/licenses/$name"
    (cd "$tree" && find usr -type f ! -name LICENSE -printf '/%p\n' | sort) > "$own/files"
    # It asks for libraries by the names of their files, as openSUSE's packages
    # and Fedora's have different ones, and for no more than is said here: what
    # rpmbuild finds by itself differs from one system to the next.
    cat > "$own/$name.spec" <<SPEC
%global __os_install_post %{nil}
%global debug_package %{nil}
%global _build_id_links none
%global _binary_payload w19.zstdio
%global _binary_filedigest_algorithm 8
%global _buildhost localhost
%global use_source_date_epoch_as_buildtime 1
%global clamp_mtime_to_source_date_epoch 1
%global build_mtime_policy clamp_to_source_date_epoch

Name: $name
Version: ${version/-/\~}
Release: 1
Summary: $about
License: MIT
URL: $home
Vendor: nomi-san
Packager: nomi-san <nomi-san@users.noreply.github.com>
AutoReqProv: no
Requires: libc.so.6(GLIBC_$(glibc))(64bit), libgcc_s.so.1()(64bit)
Requires: libEGL.so.1()(64bit), libxkbcommon.so.0()(64bit)
Requires: libwayland-client.so.0()(64bit), libwayland-egl.so.1()(64bit)
Requires: fontconfig, hicolor-icon-theme
Recommends: xdg-utils, (curl or wget), libpipewire-0.3.so.0()(64bit)

%description
ParsecDisplay adds virtual displays to the desktop: monitors that exist
only in software, at the resolution and refresh rate you need, to stream
to another device or to work without a monitor. It has a window, a tray
icon and a command line, vdd.

It needs KDE Plasma 6.3, GNOME 50 or Hyprland 0.53, or later, on Wayland.

%install
mkdir -p "%{buildroot}"
cp -a "$tree/usr" "%{buildroot}/"

%postun
# udev is told of a file that comes, but not of one that goes.
[ "\$1" -gt 0 ] || systemd-hwdb update > /dev/null 2>&1 || :

%files -f $own/files
%dir /usr/share/licenses/$name
%license /usr/share/licenses/$name/LICENSE
SPEC
    rpmbuild -bb --target x86_64 --define "_topdir $own/rpmbuild" --define "_dbpath $own/rpmdb" \
        --define "_rpmdir $own" --define "_rpmfilename $name.rpm" "$own/$name.spec" \
        > "$own/rpmbuild.log" 2>&1 || {
        cat "$own/rpmbuild.log" >&2
        exit 1
    }
    mv "$own/$name.rpm" "$file"
    echo "$file"
}

[ $# -gt 0 ] || {
    sed -n '2,/^$/s/^# \{0,1\}//p' "$0" >&2
    exit 2
}
for kind in "$@"; do
    case "$kind" in
    tar | deb | arch | rpm) "package_$kind" ;;
    *)
        echo "package-linux.sh: there is no $kind: tar, deb, arch or rpm" >&2
        exit 2
        ;;
    esac
done
