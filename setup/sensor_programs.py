"""Everything the 06cb:0081 needs from Synaptics, so that this project does not contain it.

Four programs are signed by Synaptics, and the sensor accepts no others. They are cut out of the
Windows driver, which is only unpacked, never run. The capture command is not signed: it is a list of
settings, and is built here from the sensor's own factory calibration."""
import glob
import os
import subprocess
import tempfile
import urllib.request
from hashlib import sha256
from struct import pack, unpack

FOLDER = '/var/lib/fp0081/programs'
URL = 'https://download.lenovo.com/consumer/mobiles/huy103af07m6.exe'
EXE_HASH = '2713966a9ce5906fce12d33ead81f8c15a72d7b1cbe4e523613147181ce32343'
DLL = 'synaWudfBioUsb.dll'
IN_EXE = 'app/Source/' + DLL
IN_WINDOWS = 'Windows/System32/DriverStore/FileRepository/*/' + DLL
BIGGEST = 20_000_000
# name: (first byte, place in the DLL of that driver, size there, SHA-256 of the result)
PARTS = {
    'init': (b'\x06', 0x1a12c0, 484, '854b90943a8b865ca237b686112381d15460f715c88147ff6d83d7b8d264b1db'),
    'capture_program': (b'\x06', 0x19ce30, 6676, '106d036c2b177f6d2380d3148c8737d7e1462ad7c1df6b8f93912e76f1ddcdb4'),
    'reset': (b'\x06', 0x1a14b0, 11492, '950d9bd2907aaf0c9f6be2208fa335b367db8ed0b29f4de2f41808c2fa9bc562'),
    'write_enable': (b'\x06', 0x1a41a0, 2692, 'cd3fe4e0b3be7af277dceb040bddf53bf001e0dcfffa912c9cd67b2b9c34e371'),
    'layout': (b'', 0x1bb6a0, 0x294, 'f116b70f429cef5b77a9a993e2e012b908e55e2fdf6c7f59b14fdf1f549b70f2'),
    'rx_line': (b'', 0x11faf0, 112, 'd5019510e478789334663c9c330626f38b8828145bfeac19e1d7cf86b463431c'),
}

WIDTH = 112
KEY_LINE = 56  # the middle of the sensor
# Places in the table of steps that change from line to line.
RX_PLACE, GAIN_PLACE = 0x91, 0x95
FINGER_DETECT = bytes.fromhex(
    'fbb20f00f2220f00300000004a0002002a000a00018000000a0200000b1900008813b80b01091000')
RECONSTRUCTION = bytes.fromhex('0200180025000000700070004d012000b400a0003c32321e3c0a0202')


class NotFound(Exception):
    """The programs are not in this file, or the file could not be downloaded."""


def is_right(name, data):
    return sha256(data).hexdigest() == PARTS[name][3]


def path(name):
    return os.path.join(FOLDER, name + '.bin')


def save(name, data):
    os.makedirs(FOLDER, mode=0o700, exist_ok=True)
    with open(path(name) + '.new', 'wb') as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.rename(path(name) + '.new', path(name))


def load(name):
    with open(path(name), 'rb') as f:
        data = f.read()
    if not is_right(name, data):
        raise NotFound(path(name) + ' is damaged')
    return data


def complete():
    try:
        return all(load(name) for name in PARTS)
    except (OSError, NotFound):
        return False


def cut(dll):
    """Finds the parts by their hash, so another version of the DLL works too if it has them."""
    found = {}
    for name, (front, place, size, _) in PARTS.items():
        for at in [place, *range(0, len(dll) - size + 1, 16)]:
            data = front + dll[at:at + size]
            if is_right(name, data):
                found[name] = data
                break
        else:
            raise NotFound('this driver does not contain the part "%s"' % name)
    return found


def read(file):
    with open(file, 'rb') as f:
        return f.read(BIGGEST)


def unpack_exe(exe):
    if sha256(exe).hexdigest() != EXE_HASH:
        raise NotFound('this is not the expected version of the driver')
    with tempfile.TemporaryDirectory() as folder:
        file = os.path.join(folder, 'driver.exe')
        with open(file, 'wb') as f:
            f.write(exe)
        try:
            subprocess.run(['innoextract', '--silent', '--include', IN_EXE, '-d', folder, file], check=True)
            return read(os.path.join(folder, IN_EXE))
        except (OSError, subprocess.CalledProcessError) as e:
            raise NotFound('unpacking failed: %s' % e)


def from_lenovo():
    try:
        with urllib.request.urlopen(URL, timeout=30) as reply:
            return cut(unpack_exe(reply.read(BIGGEST)))
    except OSError as e:
        raise NotFound('the download failed: %s' % e)


def from_file(file):
    """`file` is Lenovo's driver, the DLL, or the folder of a Windows drive."""
    if os.path.isdir(file):
        files = glob.glob(os.path.join(glob.escape(file), IN_WINDOWS))
        files += glob.glob(os.path.join(glob.escape(file), DLL))
    else:
        files = [file]
    problem = NotFound('there is no %s in this folder' % DLL)
    for f in files:
        try:
            data = read(f)
            return cut(data if f.lower().endswith('.dll') else unpack_exe(data))
        except NotFound as e:
            problem = e
        except OSError as e:
            problem = NotFound(str(e))
    raise problem


def windows_drives():
    """Mounted drives with a Windows that has the driver."""
    places = [p for base in ('/mnt', '/mnt/*', '/media/*/*', '/run/media/*/*') for p in glob.glob(base)]
    return [p for p in places if glob.glob(os.path.join(glob.escape(p), IN_WINDOWS))]


def store(found):
    for name, data in found.items():
        save(name, data)


def split(data):
    chunks = []
    while data:
        kind, size = unpack('<HH', data[:4])
        if kind:  # 0 only fills a gap
            chunks.append([kind, data[4:4 + size]])
        data = data[4 + size:]
    return chunks


def bitpack(values):
    """Stores the values with as few bits as possible: (bits, smallest value, bytes)."""
    low = min(values)
    bits = max((max(values) - low).bit_length(), 1)
    number = sum((v - low) << (i * bits) for i, v in enumerate(values))
    return bits, low, number.to_bytes((bits * len(values) + 7) // 8, 'little')


def capture_command(layout, rx_line, factory, key_line=bytes(WIDTH), lines=bytes(28 * 4 * WIDTH)):
    """`factory` are the 112 calibration values that each sensor carries. `key_line` and `lines`
    are a calibration of the pattern of the empty sensor; zero means none, because fp0081d takes
    that pattern away later."""
    if len(factory) != WIDTH:
        raise ValueError('unexpected factory calibration')
    chunks = split(layout)
    table = bytearray(next(c for c in chunks if c[0] == 0x34)[1])
    # As the driver does it: twice as many repeats for each of the first steps ...
    at = WIDTH
    while table[at] & 0xf8 == 0x10:
        table[at + 1] += 1
        table[at + 2] *= 2
        at += 3
    # ... and the gain of the middle line as the starting value.
    table[GAIN_PLACE] = factory[KEY_LINE]
    chunks = [c if c[0] != 0x34 else [0x34, key_line + bytes(table[WIDTH:])] for c in chunks]
    chunks += [[0x17, b''], [0x4e, FINGER_DETECT], [0x2e, RECONSTRUCTION], [0x44, pack('<L', 1)]]
    flags = [(0xff, 0x07200000 | RX_PLACE), (0xff, 0x07300000 | GAIN_PLACE)]
    flags += [(0xffffffff, 0x85000000 | i) for i in range(0, WIDTH, 4)]
    chunks.append([0x30, pack('<L', len(flags)) + b''.join(pack('<LL', *f) for f in flags) + lines])
    bits, low, packed = bitpack(factory)
    packed += bytes(-len(packed) % 4)
    chunks.append([0x43, pack('<BBH', 0x0f, 0, 0) + rx_line + pack('<BBH', (bits - 1) | 8, low, 0) + packed])
    return pack('<BHH', 2, WIDTH + 8, 0) + b''.join(pack('<HH', k, len(d)) + d for k, d in chunks)
