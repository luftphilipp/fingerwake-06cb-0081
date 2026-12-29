# How the sensor talks

*Written by Hegazymohammed for the [original project](https://github.com/Hegazymohammed/ideapad520-fingerprint-linux-06cb-0081).
The files and line numbers that it names are from there. `pv/` is python-validity.*

Device: Synaptics `06cb:0081` (57K0 FM-3297-014), Lenovo IdeaPad 520-15IKB.
Target system: Debian 13, GNOME, x86_64, fprintd 1.94.5, libfprint 1.94.9.

**How this was made.** By reading the code, and by analysing recordings, logs and captures that
already existed on the development machine. Nothing was sent to the sensor. Those recordings are
private and are not in this repository; only sizes, timings, status codes and scores are quoted.

**Labels**

| Label | Meaning |
|---|---|
| **[code]** | The code does this; file and line given |
| **[rec]** | Seen in a recording of the Lenovo driver, or in our own logs/captures from the real sensor |
| **[lib]** | Read in the libfprint 1.94.9 / fprintd source |
| **[guess]** | Plausible, not proven |

**File names.** `tools/...` is our code. `pv/...` is short for
`python-validity-0081/validitysensor/...`.

## 1. Main findings

1. **`blobs_81/capture_cmd_13729.bin` is not generic. It contains the calibration of the one sensor
   it was recorded on** (section 5.3). It probably works badly, or not at all, on other units. The
   file is already published. No fingerprint was found in it.
2. **Capture needs only a small part of python-validity.** On-chip matching, the on-chip database and
   the firmware upload are not used.
3. **Opening the sensor can format it.** If the sensor reports zero partitions, a normal open
   erases and pairs it without asking (section 8, B1). The rewrite must separate the two.
4. **Images of unrecognised fingers are written to disk**, also during login (B2).
5. **The matcher is the least proven part.** The only cleanly labelled impostor test is 100 image
   pairs, from two fingers of one person (section 7).

## 2. Architecture

```
GNOME / sudo -> PAM (pam_fprintd) -> D-Bus -> fprintd -> libfprint "virtual_device"
                                                              ^  "SCAN <id>" / "RETRY 0"
                                                              |  root-only unix socket
                                              tools/fp0081_bridge.py  (root service)
                                                |                |
                              tools/lib0081.py (capture)   tools/matcher0081.py (matching)
                                |                                |
                   pv/tls.py, flash.py, init_flash.py      tools/enhance0081.py, OpenCV SIFT
                                |
                   pv/usb.py (PyUSB) -> sensor
```

| Part | Role | Used at login? |
|---|---|---|
| `tools/fp0081_bridge.py` | Main loop, templates, talks to fprintd | yes |
| `tools/lib0081.py` | Session, capture, frame parsing | yes |
| `tools/matcher0081.py`, `enhance0081.py` | Image clean-up, SIFT + RANSAC | yes |
| `pv/usb.py`, `tls.py`, `util.py`, `blobs*.py` | Transport, encryption, signed commands | yes |
| `pv/flash.py` | Flash info and reads (writes only when pairing) | yes |
| `pv/init_flash.py` | Partitioning and pairing | only its "already paired?" check |
| `pv/sensor.py` | Register access, sensor id, reboot. The rest is for other models | pairing only |
| `pv/upload_fwext.py`, `db.py`, `init_db.py`, `init.py`, `sid.py` | Other models | no |
| `tools/pair_0081.py`, `factory_reset_0081.py` | Pairing and reset | install only |

## 3. USB transport

Vendor-specific class, full speed (12 Mbit/s), 1 configuration, 1 interface, 64-byte bulk packets.

| Endpoint | Type | Use |
|---|---|---|
| `0x01` | bulk OUT | Commands [code] `pv/usb.py:113` |
| `0x81` | bulk IN | Replies [code] `pv/usb.py:114` |
| `0x82` | bulk IN | Images on other models. Unused by our capture path and by the recorded driver [code] `pv/usb.py:119`, [rec] |
| `0x83` | interrupt IN | Events. Our capture path ignores them; the Lenovo driver receives some [rec] |
| `0x84` | interrupt IN | Not used by any code here |

- One command is one write followed by one read of at most 100 KiB; timeout 15 s
  [code] `pv/usb.py:66`, `107-117`.
- Calling `set_configuration()` on an already configured sensor makes it drop or garble the next
  reply, so it is skipped [code] `pv/usb.py:67-73`. The cause is unknown.
- Nothing in the code calls `claim_interface`; PyUSB does it implicitly.

## 4. Commands

All integers are little-endian unless noted. Replies start with a 16-bit status; `0x0000` is success
[code] `pv/util.py:6-12`. There is no checksum on plain commands. Encrypted ones carry an HMAC.

`pv/tls.py:120-126` sends commands in the clear before the handshake and encrypted after it.

| Command | Meaning | Source |
|---|---|---|
| `01` | ROM info | `pv/sensor.py:94-97` |
| `19` | Unknown init query; only the status is checked | `pv/usb.py:93` |
| `43 02` | Firmware extension info; the 0081 answers `0x04b0` (none) | `pv/usb.py:97`, [rec] |
| `06 ...` | Opaque signed blob: init 485 B, reset 11493 B, flash write-enable 2693 B, capture program 6677 B | `pv/blobs_81.py`, `blobs_81/` |
| `3e` | Flash info and partition list | `pv/flash.py:39-57` |
| `40` / `41` | Read / **write** flash: `<BBBHLL` cmd, partition, 1, 0, address, size | `pv/flash.py:131-147` |
| `3f pp` | **Erase** partition | `pv/flash.py:123-128` |
| `4f` | **Partition the flash** and exchange certificates | `pv/init_flash.py:114-130` |
| `50` | Get the sensor's signed ECDH key | `pv/init_flash.py:177-193` |
| `1a` | Commit; `0x0491` means nothing to commit | `pv/flash.py:115-120` |
| `07` / `08` | Read / write a hardware register | `pv/sensor.py:64-73` |
| `75` | Identify sensor | `pv/sensor.py:107-117` |
| `10` + 97 zero bytes | Step of the factory reset | `tools/factory_reset_0081.py:14` |
| `05 02 00` | Reboot | `pv/sensor.py:80-82` |
| `44 00 00 00` + records | TLS handshake | `pv/tls.py:134-142` |
| `02 ...` | Start capture | `tools/lib0081.py:119` |
| `78 00000000` | Poll for a frame | `tools/lib0081.py:124` |
| `78 c0120000` | Read up to 4800 bytes of a frame (`0x12c0`) | `tools/lib0081.py:135` |
| `04` | Stop capture | `tools/lib0081.py:143` |

Status codes met:

| Status | Meaning | Certainty |
|---|---|---|
| `0x0000` | OK | [code] |
| `0x0001` | Poll: no frame yet | [code] `tools/lib0081.py:128`, [rec] |
| `0x044f` | Signature validation failed | [code] `pv/util.py:9` |
| `0x0491` | Nothing to commit | [code] `pv/flash.py:118` |
| `0x04b0` | No firmware extension | [code] `pv/flash.py:96` |
| `0x04aa` | Capture program already loaded | [guess] from context, `tools/lib0081.py:116` |
| `0x0412` | `04` sent with no capture running | [guess]; all 7 cases in our logs fit |
| `0x0315` | A plain command was sent while an old encrypted session was still open; the next try works | [guess]; seen by Python and by the Rust milestone 1 test |

## 5. Protocol in detail

### 5.1 Encryption

Modelled on TLS 1.2, but **not standard**, so a stock TLS library cannot be used. Only its primitives
(P-256, AES-256-CBC, HMAC-SHA256, SHA-256) can.

| Item | Behaviour | Source |
|---|---|---|
| Cipher suite | `0xc005`, but records use HMAC-**SHA256** | `pv/tls.py:270`, `220-225` |
| Record | HMAC over (header + data), then pad, then AES-256-CBC; random IV in front | `pv/tls.py:199-225`, `370-376` |
| Padding | n bytes of value n-1 (TLS style). The stored key blob uses PKCS#7 instead | `pv/tls.py:80-86`, `522` |
| Key block | 0x120 bytes: client MAC, server MAC, client key, server key, 32 bytes each; the rest is ignored | `pv/tls.py:163-167` |
| Key exchange | Fresh host key x the sensor's fixed key (read from flash) | `pv/tls.py:158-160` |
| Client Hello | Extension length is written 2 too small, on purpose | `pv/tls.py:404` |
| Certificate | Inner lengths do not count the 2 extra bytes `ac 16` | `pv/tls.py:236-242` |
| Server Finished | Checked over a hash that does **not** include the client Finished message | `pv/tls.py:227-231`, `301-305` |
| Client auth | ECDSA signature with the paired private key | `pv/tls.py:253-256` |

The sensor's key is checked against a Synaptics public key built into the code
(`pv/tls.py:493-501`), so a fake sensor without a genuine signed key is rejected.

### 5.2 Pairing data

- Partition 1 holds blocks of `[id u16][size u16][SHA-256][body]`. Id 3 is the host certificate, 4 the
  encrypted host private key, 6 the sensor's key; `0xffff` ends the list (`pv/tls.py:411-459`).
- The key that encrypts block 4 comes from a constant in the source plus the laptop's DMI product name
  and serial (`pv/tls.py:111-118`). Partition 1 is read without TLS (`tools/lib0081.py:65`).
  **So pairing protects against mix-ups between laptops, not against someone who has the sensor and
  knows the serial.**
- The serial can be read only by root (`/sys/class/dmi/id/product_serial` has mode 0400), so any program
  that opens a session must run as root or be given the serial.
- The SHA-256 in each block does not cover the block's id [code].
- Layout: `pv/init_flash.py:56-63`. Unlike other models, the 0081 accepts it without a signature
  (`pv/init_flash.py:65-66`, [rec]).

### 5.3 The capture command holds per-sensor calibration

`capture_cmd_13729.bin` is `<BHH` (2, 120 bytes per line, 0) followed by chunks of
`[type u16][length u16][data]`. It parses exactly to the end:

| Chunk | Bytes | Name in `pv/timeslot.py` | Per-sensor? |
|---|---|---|---|
| `23`, `20`, `32` x3, `33`, `29`, `35`, `17`, `44` | small | registers, configuration | [guess] no |
| `34` | 376 | Timeslot table; its first 112 bytes are a calibration line in python-validity's builder | [guess] **yes** |
| `2f` | 4 | Lines per frame: 112 | no |
| `4e` | 40 | Looks like finger detection | unknown |
| `2e` | 28 | Image reconstruction | no |
| `30` | 12788 | Line update: 4 + 30x8 + 28x448 bytes | **yes** |
| `43` | 192 | Line update transform | **yes** |

Proof:

- The recorded sensor's factory calibration (112 values, read with command `6f`), packed with python-validity's own
  `bitpack()` (`pv/sensor.py:154-177`), is found **byte for byte** in chunk `43` at offset 120. [rec]
- Chunk `30` has exactly the size and layout that `line_update_type_1()` gives to calibration data
  (`pv/sensor.py:480-504`). In the recording the driver first runs three calibration captures, and
  this block changes between them. [rec]

`pv/sensor.py` contains code that builds such a command, but it has **not** been shown to work for the
0081. The recorded driver also fetched calibration frames with `51` commands, while python-validity
reads endpoint `0x82`. [rec]

Fingerprint check: read as a 112x112 image, chunk `30` scores at most 3 against 51 saved touches
(25 is a match). It looks like a blank-sensor calibration.

### 5.4 Frames

One frame is 13458 bytes, read as three replies of 4806 + 4806 + 3846 bytes.

```
reply: [status u16][length u16][0 u16] then rows of 120 bytes
row:   01 fe <row 1..112> <frame 1..4> b8 fa <xx> 00   then 112 pixels, 8-bit grey
```

Checked on the four raw frames we have: every row number is present and in order. Byte `xx` was `0d`
in frame 1, then `0f` and `11`; its meaning is unknown. The Python code checks neither row numbers nor
the total size (`tools/lib0081.py:98-106`). The 315 dpi figure in `matcher0081.py:1` is an estimate.

### 5.5 Timing (from our logs, measured at the TLS layer)

| Operation | Samples | Median | Max |
|---|---|---|---|
| Poll, no frame | 26897 | 2 ms | 11 ms |
| Read 4806 B | 1080 | 13 ms | 14 ms |
| Read 3846 B | 540 | 11 ms | 17 ms |
| Start capture | 149 | 41 ms | 42 ms |
| Load capture program | 14 | 40 ms | 41 ms |
| Erase partition | 5 | 213 ms | 916 ms |

Fixed waits: 3 s after a reboot (`tools/lib0081.py:51`), 2 s between open attempts (`:75`),
30 ms between polls (`:131`).

Measured on the real sensor with the Rust version (milestone 5, one run on 2026-12-26):

| Step | Time |
|---|---|
| Restart until the sensor is back on USB (it gets a new address) | 425 ms |
| Start commands and handshake on a freshly restarted sensor | 437 ms |
| Load the capture program | 38 ms |
| Time between two pictures | 66 ms |

So the fixed 3 s wait is not needed in this run. The first open after the Python service was stopped
failed once with `0x0315` and worked on the second try.

## 6. Flows

### 6.1 Open a session (`tools/lib0081.py:41-75`)

1. Find the device. `3e`: if there are no partitions, **format and pair** (6.4).
2. `01`, `19`, `43 02`, init blob (`pv/usb.py:88-105`).
3. Read 4 KiB of partition 1; check hashes; decrypt the host key; check the sensor's key.
4. TLS handshake: two round trips.
5. The first time, reboot the sensor, wait 3 s and repeat 1-4, to clear anything left by a killed
   process. Up to 6 attempts each time.

### 6.2 Capture (`tools/lib0081.py:109-149`)

Load the capture program once per session, send the capture command, poll, read 4 frames, send `04`.
Only the last frame is used. After a scan, `wait_finger_off()` starts 0.6 s captures until no frame
arrives, for at most 5 s (`:152-158`).

### 6.3 Enroll and verify (`tools/fp0081_bridge.py`)

The bridge does not know whether fprintd is enrolling or verifying. It polls the D-Bus property
`finger-needed` (`tools/fp0081_bridge.py:116-130`) and then for each touch:

1. Rejects blank images: standard deviation below 20 sends `RETRY 0` (`tools/fp0081_bridge.py:191-193`).
2. Compares with every finished template of every user. A template is "finished" when its id appears in
   a file under `/var/lib/fprint` (`tools/fp0081_bridge.py:54-63`). Score 25 or more: sends that id.
3. Otherwise sends a *candidate* id and saves the image under it (`tools/fp0081_bridge.py:101-113`).

| fprintd is... | What libfprint does with the id [lib] |
|---|---|
| verifying | Succeeds only if it equals the id stored at enrollment |
| enrolling | The first touch sets the id; later touches must give the same id, or fail with "ID Mismatch" |

### 6.4 Pairing (`pv/init_flash.py:133-209`) - destructive

Init blob, two register accesses, sensor id, reset blob, `4f` (partition), `01`, `50`, commit, TLS
handshake, erase all 5 partitions, write the pairing to partition 1, reboot.

The offline replay test was re-run for this analysis: every command up to the TLS handshake matches the
Lenovo driver (in `4f`, only the fixed parts can be compared).

### 6.5 Error handling

- Any exception in the bridge loop is logged, then the session is reopened after 2 s (`tools/fp0081_bridge.py:197-200`).
- Errors are plain `Exception` objects with text, so callers cannot tell a lost device from a wrong
  key or a protocol error.
- `capture()` always sends `04`, but if that fails too it hides the original error
  (`tools/lib0081.py:142-143`).

## 7. Matcher

Row and column offsets are removed, contrast is normalised, the image is upscaled 2x
(`tools/enhance0081.py`), then SIFT, a ratio test (0.75) and a RANSAC similarity transform. The score is
the number of consistent points; scale must be 0.85-1.15 (`tools/matcher0081.py:31-49`). Accept at 25.
Host matching is required: the 0081 has no known on-chip matching. libfprint's own minutiae matcher was tried
earlier and failed on images this small (`README.md:62-67`).

Scores recomputed on the saved captures, single image against single image:

| Set | Pairs | Median | Range | At or above 25 |
|---|---|---|---|---|
| Index vs index (same finger) | 90 | 90 | 0-180 | 65 |
| Pinky vs pinky (same finger) | 90 | 49 | 0-170 | 73 |
| Index vs pinky (different) | 100 | 0 | 0-4 | 0 |

Login does better than the single-pair rows, because it takes the best of up to 8 images.

**Limits of this evidence**

- One person, few fingers. 100 pairs from 20 images cannot show a low false-accept rate.
- The older `fingerA`/`fingerB` folders are mislabelled: many "different finger" pairs score far above
  25, up to 182. They must not be used as impostor data.
- The threshold came from 11 genuine and 4 impostor touches (`tools/matcher0081.py:55-57`).

Speed on this laptop: about 28 ms to extract features, about 3 ms per comparison.

A rewrite needs SIFT and RANSAC from somewhere, and its scores must be compared with these before the
threshold can be reused.

**Turned finger** (measured offline by turning saved captures in software, stripes removed first):
at 5 to 20 degrees, 9 or 10 of 10 touches were still accepted for both fingers. The median best
score fell from 156 to about 60 (index) and from 117 to about 75 (pinky). Not tested with a finger
really turned on the sensor.

## 8. Bugs and weaknesses

Found by reading; none was reproduced on the sensor.

| # | Severity | Problem | Where |
|---|---|---|---|
| B1 | **High** | A normal open formats and re-pairs a sensor that reports zero partitions, inside a retry loop. One wrong reply would be enough | `pv/init_flash.py:133-151`, called from `tools/lib0081.py:63` |
| B2 | **High** (privacy) | Any unmatched touch is saved as a raw image, also during login. Clean-up runs only at a later scan (after 180 s), so the last one can stay forever. The same applies to templates after `fprintd-delete` | `tools/fp0081_bridge.py:73-82`, `101-111` |
| B3 | **High** (privacy) | Debug logging is **on by default** outside the service. It writes decrypted images and the private pairing key to disk. The installed service turns it off | `tools/pv_env.py:15,22`; `pv/tls.py:533` |
| B4 | **High** (portability) | One sensor's calibration is sent to every sensor | section 5.3 |
| B5 | Medium | If DMI cannot be read (for example, not root), the key silently falls back to `VirtualBox` / `0` | `pv/tls.py:95-102` |
| B6 | Medium | If power is lost during pairing after partitioning, every later open fails until a factory reset | `pv/init_flash.py:171-205` |
| B7 | Medium | Enrollment can get stuck: if the first touch is poor, later touches do not match it and are refused as "ID Mismatch". The same happens if the candidate expires after 180 s without a touch | `tools/fp0081_bridge.py:77`, `101-108`; [lib] |
| B8 | Medium | A `SCAN` sent just as a request ends is queued by libfprint and could answer the next request in the same session. Small window; reopening the device discards one queued command. The README's "no stale scan can be queued" is too strong | `tools/fp0081_bridge.py:189-195`; [lib] |
| B9 | Medium | While waiting, it starts two `busctl` processes per poll, and also polls when idle. Wastes CPU and battery | `tools/fp0081_bridge.py:118-128`; `tools/lib0081.py:129` |
| B10 | Medium | The device path `Device/0` is fixed, so a second reader breaks it | `tools/fp0081_bridge.py:126` |
| B11 | Low | About 0.8% of handshakes use a key coordinate with a leading zero byte, sent one byte short. Probably fails; retries hide it | `pv/tls.py:71-77`, `249-251` |
| B12 | Low | A finger left on the sensor for over 5 s is scanned again and can use up a second attempt | `tools/lib0081.py:152-158` |
| B13 | Low | The status of flash write-enable is ignored before a write | `pv/flash.py:141` |
| B14 | Low | Reply lengths, row numbers and padding are not checked; a short reply gives a confusing error or a wrong image | `tools/lib0081.py:98-106`; `pv/tls.py:85-86` |
| B15 | Low | No handler for SIGTERM, so stopping the service leaves the capture running. The next open repairs this with a reboot | `tools/fp0081_bridge.py:154-200` |

Also: the service runs as root without systemd sandboxing (`install.sh:49-54`), and the socket must stay
root-only, because anyone who can write to it can claim a scan.

## 9. Dependencies

| Python package | Version here | Used for |
|---|---|---|
| python3-usb (PyUSB) | 1.2.1 | USB |
| python3-cryptography | 43.0.0 | P-256, AES, HMAC |
| python3-opencv | 4.10.0 | SIFT, RANSAC |
| python3-numpy | 2.2.4 | Image maths |
| python3-yaml | not recorded | Installed by `install.sh:17`; no import seen in the code read |

Also `busctl`, fprintd, and libfprint's `virtual_device` (a debugging driver, enabled by an environment
variable). The service was using about 170 MB of memory when checked.

## 10. What is not known

| Question | How to find out | Touches the sensor? |
|---|---|---|
| Does the capture command work on another 0081? | A second laptop with this sensor | yes, another unit |
| Can a calibrated command be built for any 0081? | First offline: rebuild the recorded command from the recorded calibration replies | offline first |
| What is inside the `06` blobs? | Signed and apparently encrypted; probably not knowable. Replay them unchanged | no |
| What do `19`, registers `0x8000205c` / `0x80002080` and `10` do? | Study the driver; until then copy the order exactly | no |
| Meaning of `xx` in the row header | Compare more raw frames, with and without a finger | captures only |
| Can interrupts on `0x83` replace polling? | Recorded driver got `02010050f0` 12 times; test during a capture | yes, no flash writes |
| Why does `set_configuration()` break replies? | USB trace with usbmon | yes, no flash writes |
| Real false-accept rate | Touches from several consenting people | captures only |
| Are replies whose size is a multiple of 64 bytes ended by an empty packet? | Check with usbmon; matters for libusb code | yes, no flash writes |

## 11. What the rewrite has to do

**Needed for login:** open, init, read the pairing, handshake, capture, parse frames, match, report.

**Needed once:** pairing. It is the only part that writes to flash. The new driver can use the existing
pairing if it derives the same key, so pairing could stay in Python at first.

**Not needed:** `pv/db.py`, `init_db.py`, `sid.py`, `upload_fwext.py`, the blobs of other models, and most
of `pv/sensor.py` (its calibration code is useful as a reference).

**Offline tests are possible** for commands, records, pairing blocks and frames. Recordings contain keys and
fingerprints, so test data for the repository must be synthetic.
