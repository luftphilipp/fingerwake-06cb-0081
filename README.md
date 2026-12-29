<p align="center"><img src="docs/images/banner-en.svg" alt="Fingerwake: the fingerprint sensor 06cb:0081 on Linux" width="760"></p>

# Fingerwake (06cb:0081): Synaptics fingerprint driver for Linux

<p align="center"><b>English</b> · <a href="README.de.md">Deutsch</a></p>

Your laptop has a fingerprint reader, but Linux ignores it? If it is the Synaptics **06cb:0081**, this
project wakes it up: for `sudo`, the lock screen and login. One command leads you through everything.

It is made for Debian, Ubuntu and Linux Mint. The sensor is built into laptops such as the Lenovo Yoga
720-15IKB and IdeaPad 520-15IKB.

Do you have this sensor? This command shows a line if you do: `lsusb -d 06cb:0081`

## At a glance

| | |
|---|---|
| USB ID | `06cb:0081` (vendor Synaptics, Inc.; also written 06CB:0081 or `VID_06CB&PID_0081`) |
| Sensor | Synaptics / Validity 57K0 FM-3297-014, firmware 6.7, match on host |
| Laptops | 16 Lenovo models of the Yoga, IdeaPad, Flex and V series, see [the list](#which-laptops-have-this-sensor); tested on the Yoga 720-15IKB (80X7) |
| Systems | Debian, Ubuntu, Linux Mint, with fprintd and systemd |
| Typical signs | `fprintd-enroll` says "No devices available"; the settings show no fingerprint login |
| Not needed | a changed kernel, a changed libfprint, Wine or Windows |

## Install

```
git clone https://github.com/luftphilipp/fingerwake-06cb-0081
cd fingerwake-06cb-0081
./install.sh
```

That is all. It checks your laptop first, builds the program, and then leads you through the setup: what to
press, when to touch the sensor and when to lift your finger. Later, start it again at any time with
**`fp0081`** or from the app menu.

<p align="center"><img src="docs/images/setup-en.svg" alt="The setup in the terminal" width="760"></p>

<details><summary>See how a finger is added and tested</summary>

<p align="center"><img src="docs/images/enroll-en.svg" alt="Adding a finger" width="760"></p>

<p align="center"><img src="docs/images/test-en.svg" alt="Testing the finger" width="760"></p>

</details>

## If something does not work

| Problem | What helps |
|---|---|
| Anything | `fp0081 doctor` finds the problem and says what to do |
| Your finger is often not recognised | `fp0081 finger` and add it again |
| It reacts without a finger, or not at all | `fp0081 calibrate` |
| The download from Lenovo fails | `fp0081 windows FILE` with Lenovo's driver file, or with the folder of your Windows drive |
| It stopped after you used Windows | `fp0081`, and pair it again |
| You want to get rid of it | `fp0081 remove` |

Your password always keeps working.

<p align="center"><img src="docs/images/doctor-en.svg" alt="fp0081 doctor finds problems" width="760"></p>

## Can it break my laptop?

It is made so that it leaves other laptops alone:

<p align="center"><img src="docs/images/safety-en.svg" alt="Five checks before the sensor is paired" width="760"></p>

- Without a built-in 06cb:0081 it stops and changes nothing.
- Before it writes to the sensor, it checks the firmware, the kind of sensor and its memory chip. If one of
  them is not what was tested, it stops.
- Pairing **erases what is stored in the sensor**, so fingerprint login in Windows must be set up again. It
  happens only after you say yes, not with a nearly empty battery, and Ctrl+C cannot interrupt it.
- If a step fails, the changes to your system are undone. A failed pairing can be repeated.
- If the test finds that a wrong finger is accepted, that finger is deleted.

## Which laptops have this sensor?

These Lenovo models were reported with a `06cb:0081`. **Fingerwake itself is tested only on the Yoga 720-15IKB.**

| Series | Models |
|---|---|
| Yoga | 520-14IKB (81C8)*, 530-14IKB (81EK), 530-14ARR (81H9), 720-13IKB (80X6), **720-15IKB (80X7)**, 730-13IKB (81CT), 920-13IKB (80Y7), C930-13IKB (81C4) |
| IdeaPad | 320-15IKB (81G3), 520-15IKB (81BF), 520S-14IKB (80X2) |
| Flex | 5-1470 (81C9)*, 5-1570 (81CA), 6-14ARR (81HA), 6 (81EM)* |
| V series | V330-15IKB (81AX) |

Source: [Linux hardware database](https://linux-hardware.org/?id=usb:06cb-0081). Models with * come from
[Lenovo's driver page](https://support.lenovo.com/in/en/downloads/ds500624/) or a driver database.

Not every laptop of a series has the sensor, and there are several variants of it. If yours is a variant that
was not tested, Fingerwake stops before it erases anything.

## Does it work with other fingerprint sensors?

No, only with **06cb:0081**. Every kind of sensor speaks its own language and needs its own programs, so this
one refuses all others on purpose. Find out what you have with `lsusb`, then look here:

- [Sensors that Linux supports already](https://fprint.freedesktop.org/supported-devices.html): just use the settings of your desktop.
- `138a:0090`, `138a:0097`, `138a:009d`, `06cb:009a`: see [python-validity](https://github.com/uunicorn/python-validity).

## How well is it tested?

**Experimental.** Tested by one person, on one day, on one Lenovo Yoga 720-15IKB with Linux Mint 27:

| Version 2.0 with the real sensor | Result |
|---|---|
| Enrolled finger recognised | 4 of 4, score 35 to 90 (15 needed) |
| Other fingers of the same person refused | 4 of 4, highest score 5 |
| `sudo` and lock screen of Linux Mint | work |

Not tested yet: fingers of other people, `install.sh` as a whole, and other Debian and Ubuntu versions. Read
[SECURITY.md](SECURITY.md) before you use it for login.

## How it works

<p align="center"><img src="docs/images/how-en.svg" alt="From the finger to the unlocked screen" width="760"></p>

`fp0081d` is a small service in Rust. It talks to the sensor over an encrypted connection, compares the
pictures with OpenCV, and tells fprintd which finger it was. Everything that knows fprintd (sudo, login, lock
screen) can then use it. The guide `fp0081` is written in Python.

| Folder | What is in it |
|---|---|
| `setup/` | the guide, the checks of the laptop, the pairing |
| `fp0081d/` | the service |
| `packaging/`, `install.sh` | the Debian package |
| `docs/protocol.md` | how the sensor talks |

The sensor accepts some programs only with a signature of Synaptics. They are **not part of this project**:
the setup takes them from Lenovo's own Windows driver (checked by its SHA-256, unpacked, never run).

Tests, all without a sensor:

```
python3 setup/tests/test_setup.py
dbus-run-session -- python3 setup/tests/test_fingers.py
cd fp0081d && cargo test && cargo build --examples && python3 tests/test_with_fprintd.py
```

## Thanks and license

MIT, see [LICENSE](LICENSE). Based on
[ideapad520-fingerprint-linux-06cb-0081](https://github.com/Hegazymohammed/ideapad520-fingerprint-linux-06cb-0081)
by Hegazymohammed, who found out how this sensor works and wrote the service, and on
[python-validity](https://github.com/uunicorn/python-validity) by uunicorn (`setup/validitysensor/`).

This project has nothing to do with Synaptics or Lenovo.
