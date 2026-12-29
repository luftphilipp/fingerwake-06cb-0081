#!/usr/bin/env python3
"""Tests fp0081d together with the real fprintd program, without touching the login system.

Everything is private and temporary: an own D-Bus, an own copy of fprintd running as the normal
user, empty folders, made-up fingers and a pretend sensor. Run from fp0081d/:
  cargo build --examples && python3 tests/test_with_fprintd.py
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

import dbus
import dbus.lowlevel
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

HERE = os.path.dirname(os.path.abspath(__file__))
SERVICE = os.path.join(os.environ.get('CARGO_TARGET_DIR', os.path.join(HERE, '../target')), 'debug/examples/simulated_service')
work = tempfile.mkdtemp(prefix='fp0081d-e2e-')
os.chmod(work, 0o700)
path = lambda n: os.path.join(work, n)  # noqa: E731
processes = []
BUS = 'org.freedesktop.DBus'


def start(name, cmd, **kw):
    p = subprocess.Popen(cmd, env=env, stdout=open(path(name + '.log'), 'w'), stderr=subprocess.STDOUT, text=True, **kw)
    processes.append(p)
    return p


def log(name):
    return open(path(name + '.log')).read()


def until(what, check, limit=10):
    end = time.time() + limit
    while time.time() < end:
        if check():
            return
        time.sleep(0.05)
    raise SystemExit('FAILED: %s\n%s' % (what, '\n'.join('--- %s\n%s' % (n, log(n)[-1500:]) for n in ('fprintd', 'service'))))


class Polkit(dbus.service.Object):
    """Allows everything; exists only on the private bus."""

    @dbus.service.method('org.freedesktop.PolicyKit1.Authority', in_signature='(sa{sv})sa{ss}us', out_signature='(bba{ss})')
    def CheckAuthorization(self, subject, action, details, flags, cancel_id):
        return (True, False, dbus.Dictionary({}, signature='ss'))

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='ss', out_signature='v')
    def Get(self, i, n):
        return dbus.UInt32(0) if n == 'BackendFeatures' else 'test'

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='s', out_signature='a{sv}')
    def GetAll(self, i):
        return {'BackendName': 'test', 'BackendVersion': '1', 'BackendFeatures': dbus.UInt32(0)}


def client(*cmd):
    """Runs one of the fprintd-* programs on the private bus."""
    p = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    processes.append(p)
    lines = []
    t = threading.Thread(target=lambda: [lines.append(x) for x in p.stdout], daemon=True)
    t.start()
    p.lines, p.reader = lines, t
    return p


def touch(finger, shift):
    service.stdin.write('%d %s\n' % (finger, shift))
    service.stdin.flush()


def finish(p, word):
    try:
        p.wait(15)
    except subprocess.TimeoutExpired:
        p.kill()
    p.reader.join(2)
    out = ''.join(p.lines)
    if word not in out:
        raise SystemExit('FAILED: expected "%s" in:\n%s\n--- service\n%s' % (word, out, log('service')))
    return out


def saved():
    return sorted(os.listdir(path('templates'))) if os.path.isdir(path('templates')) else []


def verify(finger, shift, word):
    p = client('fprintd-verify')
    until('fprintd-verify starts', lambda: any('Verify started' in x or 'erifying' in x for x in p.lines))
    time.sleep(0.3)
    begin = time.time()
    touch(finger, shift)
    until('a result', lambda: any('Verify result' in x for x in p.lines))
    took = time.time() - begin
    finish(p, word)
    print('ok  finger %d: %s (%.0f ms after the touch)' % (finger, word, took * 1000))


def fake_signals():
    """Any program may send signals directly to our service. They must have no effect."""
    device = '/net/reactivated/Fprint/Device/0'
    other = dbus.bus.BusConnection('unix:path=' + path('bus'))  # an ordinary program
    daemon = dbus.Interface(other.get_object(BUS, '/org/freedesktop/DBus'), BUS)
    ours = [n for n in daemon.ListNames() if n.startswith(':') and daemon.GetConnectionUnixProcessID(n) == service.pid]

    def fake(needed):
        m = dbus.lowlevel.SignalMessage(device, 'org.freedesktop.DBus.Properties', 'PropertiesChanged')
        m.append('net.reactivated.Fprint.Device', {'finger-needed': dbus.Boolean(needed)},
                 dbus.Array([], signature='s'), signature='sa{sv}as')
        send(m)

    def send(m):
        for n in ours:
            m.set_destination(n)
            other.send_message(m)
        other.flush()

    assert ours
    time.sleep(1)
    before = log('service')
    fake(True)
    time.sleep(0.5)
    touch(1, 2.0)
    time.sleep(2)
    assert log('service') == before, 'the sensor was used although fprintd did not ask:' + log('service')[len(before):]
    print('ok  a fake "finger needed" is ignored')

    p = client('fprintd-verify')
    until('fprintd-verify starts', lambda: any('Verify started' in x or 'erifying' in x for x in p.lines))
    time.sleep(0.3)
    fake(False)
    m = dbus.lowlevel.SignalMessage('/org/freedesktop/DBus', BUS, 'NameOwnerChanged')
    m.append('net.reactivated.Fprint', ':1.1', '', signature='sss')
    send(m)
    # The touch from above is still waiting in the pretend sensor and is recognised now.
    finish(p, 'verify-match')
    print('ok  a fake "finger not needed" and a fake end of fprintd are ignored')

    # A touch before the check began must not answer it, also not for the same program.

    fprint = dbus.Interface(other.get_object('net.reactivated.Fprint', device), 'net.reactivated.Fprint.Device')
    fprint.Claim('')
    fake(True)
    time.sleep(0.5)
    before = log('service')
    touch(2, 0.0)
    time.sleep(2)
    assert log('service') == before
    fprint.Release()
    print('ok  no touch is read before a check begins')
    p = client('fprintd-verify')  # uses up the touch that is still waiting
    finish(p, 'verify-no-match')
    time.sleep(1)


try:
    config = path('bus.conf')
    open(config, 'w').write('''<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd"><busconfig><listen>unix:path=%s</listen><servicedir>%s</servicedir>
 <policy context="default"><allow user="*"/><allow own="*"/><allow send_destination="*"/><allow receive_sender="*"/></policy></busconfig>''' % (path('bus'), work))
    open(path('net.reactivated.Fprint.service'), 'w').write('[D-BUS Service]\nName=net.reactivated.Fprint\nExec=/usr/libexec/fprintd\n')
    env = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + path('bus'), STATE_DIRECTORY=path('fprint'),
               FP_VIRTUAL_DEVICE=path('sock'), FP_VIRTUAL_DEVICE_HOT_SECONDS='-1', LC_ALL='C')
    os.mkdir(path('fprint'), 0o700)
    start('bus', ['dbus-daemon', '--nofork', '--config-file=' + config])
    until('the private bus starts', lambda: os.path.exists(path('bus')))

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.bus.BusConnection('unix:path=' + path('bus'))
    name = dbus.service.BusName('org.freedesktop.PolicyKit1', bus)
    polkit = Polkit(bus, '/org/freedesktop/PolicyKit1/Authority')
    threading.Thread(target=GLib.MainLoop().run, daemon=True).start()

    fprintd = start('fprintd', ['/usr/libexec/fprintd', '--no-timeout'])
    until('fprintd starts', lambda: bus.name_has_owner('net.reactivated.Fprint'))
    service = start('service', [SERVICE, path('sock'), path('templates'), path('fprint')], stdin=subprocess.PIPE)
    until('the service starts', lambda: 'ready' in log('service'))

    p = client('fprintd-enroll', '-f', 'right-index-finger')
    until('enrolling starts', lambda: any('Enrolling' in x for x in p.lines))
    time.sleep(0.3)
    for n in range(5):
        touch(1, n * 1.5)
        until('enroll stage %d' % (n + 1), lambda: sum('Enroll result' in x for x in p.lines) > n)
        if n < 4:
            time.sleep(0.9)  # lift the finger
    finish(p, 'enroll-completed')
    until('the finger is saved', lambda: len(saved()) == 1, 5)
    pictures = len(os.listdir(path('templates/' + saved()[0])))
    print('ok  enrolled with 5 touches, %d pictures saved after fprintd stored the finger' % pictures)

    time.sleep(1)
    verify(1, 3.0, 'verify-match')
    time.sleep(1)
    verify(2, 0.0, 'verify-no-match')
    fake_signals()
    assert len(saved()) == 1, 'an unknown finger was saved'
    print('ok  the unknown finger was not saved')

    fprintd.terminate()
    fprintd.wait()
    until('the name is gone', lambda: not bus.name_has_owner('net.reactivated.Fprint'))
    fprintd = start('fprintd', ['/usr/libexec/fprintd', '--no-timeout'])
    until('fprintd starts again', lambda: bus.name_has_owner('net.reactivated.Fprint'))
    time.sleep(1)
    verify(1, 2.0, 'verify-match')
    print('ok  works after a restart of fprintd')

    # The normal case on a real system: fprintd is not running and is started by the request.
    fprintd.terminate()
    fprintd.wait()
    until('the name is gone', lambda: not bus.name_has_owner('net.reactivated.Fprint'))
    time.sleep(1)
    assert not bus.name_has_owner('net.reactivated.Fprint'), 'our service must not start fprintd'
    verify(1, 1.0, 'verify-match')
    print('ok  works when the request itself starts fprintd')

    finish(client('fprintd-delete', os.environ.get('USER', 'root')), 'deleted')
    until('the pictures are deleted', lambda: not saved(), 35)
    print('ok  deleting the finger deleted its pictures')
    service.stdin.close()
    assert service.wait(5) == 0
    print('ALL OK')
finally:
    for p in processes:
        if p.poll() is None:
            p.terminate()
    if '--keep' in sys.argv:
        print('kept', work)
    else:
        shutil.rmtree(work, ignore_errors=True)
