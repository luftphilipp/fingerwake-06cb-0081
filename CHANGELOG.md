# Changes

## 2.0.1

First version of this project; the entries below are from the one that it is based on.

- One command, `fp0081`, leads through everything in German or English, finds problems and removes itself again.
- The files of Synaptics are gone. The setup takes them from Lenovo's driver, a local file or a Windows drive.
- The capture command is built for each sensor from its own factory calibration.
- Before erasing anything, the firmware, the kind of sensor and the size of its memory are checked. Before, a
  sensor with a smaller memory chip would have been erased and could then not have been paired.
- Fixed: about 1 of 130 connections during the pairing failed (a key that starts with zeros was sent too short).
- Fixed: the service was started again every 5 seconds, forever, if a file was missing.
- Updated zbus because of RUSTSEC-2026-0724 (a local user could cut the service off from D-Bus).
- Removed: the Python service, the window `fp0081-ui` (desktops have their own) and code for other sensors.

## 1.6.0

- **Uses Debian's own USB library** instead of an older copy inside the program, so that Debian's security updates
  reach it. Building it yourself now needs `libusb-1.0-0-dev`.
- **Empty answers of the sensor are refused** at once. They were harmless before, because they failed later.
- **Removed unused Python code** (`save` and `load` in `tls.py`) that could have run code from a file.
- **The test and install scripts** stop if other users can change the program that root is about to run, and
  test with a copy that only root can change.

## 1.5.0

- **The service starts on a fresh system** too. Before, it failed if `/var/lib/fp0081` or fprintd's folder was missing.
- **Only the sensor inside the laptop is used.** One that is plugged in from outside, directly or through a hub, is
  ignored: it could be a fake.
- **The C++ code is built with extra protection** that ends the program if a mistake writes past the end of a buffer.

## 1.4.0

- **Newer encryption libraries.** The old one (`p256` 0.13) used a part with a known weakness. A recorded
  session shows that the service still sends exactly the same bytes as the Python version.
- **The connection to the sensor closes after 5 seconds** without a request, before it was 30. Old answers of the
  sensor could be played back while it is open.
- **`uninstall.sh` and `settings.sh undo`** take out only what `settings.sh` added to the login settings. Before,
  an old copy of the whole file was put back, which could undo a system update.
- `uninstall.sh` stops if the Debian package is installed, and tells you how to remove it.

## 1.3.0

- **No more stored pictures:** the Rust service saves only the points that it compares. Pictures from older
  versions are replaced when the sensor works, so your fingers stay. Going back to an older version or
  to the Python service means adding them again. Deleting a file does not always wipe it from the disk.
- **Tighter limits for the Rust service:** it can no longer see password files, keys, Wi-Fi settings, logs or
  backups, and can start programs only from `/usr`. It still has the user id of root.
- **The Python service has limits too** when it is installed with the new `install.sh`.

## 1.2.0

- **Stricter matching:** a touch is accepted only when two comparisons reach the limit, not one. Every
  point of a picture counts once. Your finger may need a second touch a little more often.
- **Fake messages are ignored:** other programs could tell the service that a finger is needed, or not
  needed. Now it checks that the message comes from fprintd.
- **`install.sh` asks before it erases the sensor's pairing.** Only the pairing tool can format the sensor.
