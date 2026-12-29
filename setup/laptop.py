"""What Linux knows about this laptop: the sensor on the USB bus, other programs, the battery."""
import os
import subprocess
import time

USB = '/sys/bus/usb/devices'
POWER = '/sys/class/power_supply'
# These programs talk to the same sensor or replace fprintd.
RIVALS = ('open-fprintd', 'python3-validity', 'fp0081-bridge')
# Left by an installation by hand of the project that this one is based on. Systemd prefers it.
OLD_UNIT = '/etc/systemd/system/fp0081d.service'


def _read(*path):
    try:
        with open(os.path.join(*path)) as f:
            return f.read().strip()
    except OSError:
        return ''


def sensors():
    """The sensors inside the laptop: (name of the USB port, bus, address). One that was plugged in
    from outside does not count: it could be a fake, or belong to somebody else."""
    found = []
    for name in sorted(os.listdir(USB)) if os.path.isdir(USB) else []:
        if (_read(USB, name, 'idVendor'), _read(USB, name, 'idProduct')) != ('06cb', '0081'):
            continue
        ports = name.split('.')
        ways = ['.'.join(ports[:n]) for n in range(1, len(ports) + 1)]
        bus, address = _read(USB, name, 'busnum'), _read(USB, name, 'devnum')
        if bus and address and all(_read(USB, way, 'removable') != 'removable' for way in ways):
            found.append((name, int(bus), int(address)))
    return found


def wait_for_sensor(seconds=10, not_address=None):
    """Its (bus, address), as soon as it is there. After a restart it has a new address."""
    end = time.monotonic() + seconds
    while True:
        found = sensors()
        if len(found) == 1 and found[0][1:] != not_address:
            return found[0][1:]
        if time.monotonic() > end:
            return found[0][1:] if len(found) == 1 else None
        time.sleep(0.1)


def replug():
    """The same as pulling out the sensor and plugging it in again. Erases nothing."""
    for name, _, _ in sensors():
        for value in '01':
            try:
                with open(os.path.join(USB, name, 'authorized'), 'w') as f:
                    f.write(value)
            except OSError:
                return False
            time.sleep(1)
    return wait_for_sensor() is not None


def enough_power():
    """False if the battery could run empty while the sensor is being written."""
    supplies = os.listdir(POWER) if os.path.isdir(POWER) else []
    if any(_read(POWER, s, 'type') != 'Battery' and _read(POWER, s, 'online') == '1' for s in supplies):
        return True
    levels = [_read(POWER, s, 'capacity') for s in supplies
              if _read(POWER, s, 'type') == 'Battery' and _read(POWER, s, 'scope') != 'Device']
    return all(int(level) >= 20 for level in levels if level.isdigit())


def active(service):
    try:
        return subprocess.run(['systemctl', 'is-active', '--quiet', service]).returncode == 0
    except OSError:
        return False  # a system without systemd


def rivals():
    return [r for r in RIVALS if active(r)]
