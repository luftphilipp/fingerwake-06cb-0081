#!/bin/bash
# Builds the Debian package into packaging/out. Needs the tools that install.sh installs, no sudo.
set -e
[ "$(id -u)" != 0 ] || { echo "Run it as your normal user, without sudo."; exit 1; }
cd "$(dirname "$0")/.."
arch=$(dpkg --print-architecture)
homepage=https://github.com/luftphilipp/fingerwake-06cb-0081
maintainer="luftphilipp <333669253+luftphilipp@users.noreply.github.com>"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' fp0081d/Cargo.toml | head -1)
work=$(mktemp -d)
trap 'rm -rf "${work:?}"' EXIT
umask 022

# Without this the program would contain the path of your home folder.
export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$HOME=/build"
export CXXFLAGS="${CXXFLAGS:--O2} -ffile-prefix-map=$HOME=/build" CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$work/target}
(cd fp0081d && "${CARGO:-cargo}" build --release --locked)

root=$work/fp0081d
share=$root/usr/share/fp0081d
doc=$root/usr/share/doc/fp0081d
install -D -m 0755 "$CARGO_TARGET_DIR/release/fp0081d" "$root/usr/libexec/fp0081d"
install -D -m 0644 fp0081d/fp0081d.service "$root/usr/lib/systemd/system/fp0081d.service"
install -D -m 0644 packaging/fp0081.desktop "$root/usr/share/applications/fp0081.desktop"
install -D -m 0644 -t "$share" setup/*.py
install -D -m 0644 -t "$share/validitysensor" setup/validitysensor/*.py
chmod 0755 "$share/fp0081.py"
mkdir -p "$root/usr/bin" "$root/DEBIAN" "$doc" "$work/debian"
ln -s ../share/fp0081d/fp0081.py "$root/usr/bin/fp0081"
install -m 0755 packaging/postinst packaging/prerm packaging/postrm "$root/DEBIAN/"
# The long license text comes from the LICENSE file.
sed -n '/^Permission/,/^SOFTWARE\./p' LICENSE | sed 's/^$/./; s/^/ /' > "$work/mit"
sed -e "/@MIT@/{r $work/mit" -e 'd}' packaging/copyright > "$doc/copyright"
printf 'fp0081d (%s) unstable; urgency=low\n\n  * See %s\n\n -- %s  %s\n' "$version" "$homepage" \
    "$maintainer" "$(LC_ALL=C date -R)" | gzip -9n > "$doc/changelog.gz"
# Which library packages the program needs.
printf 'Source: fp0081d\n\nPackage: fp0081d\nArchitecture: any\n' > "$work/debian/control"
libraries=$(cd "$work" && dpkg-shlibdeps -O fp0081d/usr/libexec/fp0081d 2> /dev/null | sed 's/^shlibs:Depends=//')
[ -n "$libraries" ] || { echo "dpkg-shlibdeps found no libraries"; exit 1; }
cat > "$root/DEBIAN/control" << CONTROL
Package: fp0081d
Version: $version
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $libraries, fprintd, innoextract, python3, python3-gi, python3-usb, python3-cryptography
Recommends: libpam-fprintd
Section: admin
Priority: optional
Homepage: $homepage
Description: driver for the Synaptics fingerprint sensor 06cb:0081
 Makes the fingerprint sensor 06cb:0081 work with fprintd, so that sudo, the
 lock screen and the login screen can use it. It is found in laptops such as
 the Lenovo Yoga 720-15IKB and IdeaPad 520-15IKB.
 .
 After installing, run "fp0081". It leads through the setup, and asks before
 it pairs the sensor, because pairing erases the fingerprint setup of Windows.
CONTROL
(cd "$root" && find . -type f ! -path './DEBIAN/*' -printf '%P\0' | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
mkdir -p packaging/out
dpkg-deb --root-owner-group --build "$root" packaging/out > /dev/null
echo "packaging/out/fp0081d_${version}_$arch.deb"
