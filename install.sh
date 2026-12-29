#!/bin/bash
# Builds and installs everything, then starts the guide. Start it as your normal user:
#   ./install.sh
#   ./install.sh --build-only    only makes the package in packaging/out
set -e
cd "$(dirname "$0")"
case ${LC_ALL:-${LC_MESSAGES:-$LANG}} in de*) de=yes ;; *) de= ;; esac
t() { [ -n "$de" ] && echo "$1" || echo "$2"; }
stop() { t "$1" "$2" >&2; exit 1; }
rust=1.89 # as in fp0081d/Cargo.toml

[ "$(id -u)" != 0 ] || stop "Bitte ohne sudo starten." "Please start it without sudo."
command -v apt-get dpkg python3 > /dev/null ||
    stop "Das geht nur mit Debian, Ubuntu, Linux Mint und Verwandten. Es wurde nichts geändert." \
        "This needs Debian, Ubuntu, Linux Mint or a relative of them. Nothing was changed."
if [ "$1" != --build-only ]; then
    python3 -B -c 'import sys; sys.path.insert(0, "setup"); import laptop; sys.exit(not laptop.sensors())' ||
        stop "Dieser Laptop hat keinen Sensor 06cb:0081. Es wurde nichts geändert." \
            "This laptop has no sensor 06cb:0081. Nothing was changed."
    t "Ich installiere Bauwerkzeuge (etwa 500 MB), baue das Programm (etwa 5 Minuten) und richte es ein.
Der Sensor wird erst nach einer weiteren Frage verändert." \
        "I will install build tools (about 500 MB), build the program (about 5 minutes) and set it up.
The sensor is changed only after another question."
    read -r -p "$(t 'Weiter? [J/n] ' 'Go on? [Y/n] ')" answer
    case $answer in [nN]*) exit 1 ;; esac
fi

new_enough() { [ -n "$1" ] && dpkg --compare-versions "$1" ge $rust; }
candidate() { apt-cache policy "$1" 2> /dev/null | sed -n 's/^  \(Candidate\|Installationskandidat\): *\([0-9][^ ]*\)/\2/p'; }
export LC_MESSAGES=C.UTF-8 LANGUAGE=C
sudo apt-get update -q || true
tools="g++ pkg-config dpkg-dev libopencv-features2d-dev libopencv-calib3d-dev libusb-1.0-0-dev"
cargo=
if new_enough "$(cargo --version 2> /dev/null | cut -d' ' -f2)"; then
    cargo=cargo # already here, for example from rustup.rs
elif new_enough "$(candidate cargo)"; then
    cargo=cargo tools="$tools cargo"
else
    # Ubuntu 24.04 and Mint 22 have newer versions under other names.
    for package in $(apt-cache pkgnames cargo-1. | grep -E '^cargo-1\.[0-9]+$' | sort -V); do
        if [ -z "$cargo" ] && new_enough "${package#cargo-}"; then
            cargo=$package tools="$tools $package rustc-${package#cargo-}"
        fi
    done
    [ -n "$cargo" ] || [ -z "$(candidate rustup)" ] || tools="$tools rustup"
fi
missing=
for package in $tools; do
    dpkg-query -W -f '${Status}' "$package" 2> /dev/null | grep -q "ok installed" || missing="$missing $package"
done
# shellcheck disable=SC2086
[ -z "$missing" ] || sudo apt-get install -y --no-install-recommends $missing
work=$(mktemp -d)
trap 'rm -rf "${work:?}"' EXIT
if [ -z "$cargo" ]; then
    command -v rustup > /dev/null ||
        stop "Rust ist zu alt (nötig: $rust). Installiere es von https://rustup.rs und starte noch einmal." \
            "Rust is too old (needed: $rust). Install it from https://rustup.rs and start again."
    cargo=cargo
    export RUSTUP_HOME=$work/rustup RUSTUP_TOOLCHAIN=stable
    rustup toolchain install stable --profile minimal
elif [ "$cargo" != cargo ]; then
    export RUSTC=/usr/bin/rustc-${cargo#cargo-}
fi
[ -d ~/.cargo ] || export CARGO_HOME=$work/cargo
CARGO=$cargo bash packaging/build-deb.sh
# shellcheck disable=SC2086
[ -z "$missing" ] || sudo apt-mark auto $missing > /dev/null
[ "$1" != --build-only ] || exit 0

package=$(find "$PWD/packaging/out" -name 'fp0081d_*.deb' -printf '%T@ %p\n' | sort -n | tail -1 | cut -d' ' -f2-)
sudo apt-get install -y "$package"
t "Fertig installiert. Die Bauwerkzeuge kannst du später entfernen mit: sudo apt autoremove" \
    "Installed. You can remove the build tools later with: sudo apt autoremove"
unset LC_MESSAGES LANGUAGE
rm -rf "${work:?}"
exec fp0081 --lang "$(t de en)"
