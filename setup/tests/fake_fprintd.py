"""A pretend fprintd with the log of the service, on a private D-Bus. Arguments: log file, mode."""
import sys

from gi.repository import Gio, GLib

log, mode = open(sys.argv[1], 'a', buffering=1), sys.argv[2]
XML = '''<node><interface name="net.reactivated.Fprint.Manager">
<method name="GetDevices"><arg type="ao" direction="out"/></method></interface>
<interface name="net.reactivated.Fprint.Device">
<method name="Claim"><arg type="s" direction="in"/></method><method name="Release"/>
<method name="ListEnrolledFingers"><arg type="s" direction="in"/><arg type="as" direction="out"/></method>
<method name="DeleteEnrolledFinger"><arg type="s" direction="in"/></method>
<method name="EnrollStart"><arg type="s" direction="in"/></method><method name="EnrollStop"/>
<method name="VerifyStart"><arg type="s" direction="in"/></method><method name="VerifyStop"/>
<property name="name" type="s" access="read"/><property name="num-enroll-stages" type="i" access="read"/>
</interface></node>'''
OTHER, OURS = '/net/reactivated/Fprint/Device/0', '/net/reactivated/Fprint/Device/1'
node = Gio.DBusNodeInfo.new_for_xml(XML)
touches = {'enroll': 0, 'verify': 0}
known = []


def signal(name, result, done):
    bus.emit_signal(None, OURS, 'net.reactivated.Fprint.Device', name, GLib.Variant('(sb)', (result, done)))


def later(action):
    GLib.timeout_add(30, lambda: (action(), False)[1])


def lift(then=lambda: None):
    if mode != 'stuck':
        later(lambda: (log.write('finger lifted\n'), then()))


def enroll():
    touches['enroll'] += 1
    if mode == 'never-fits' and touches['enroll'] > 1 or touches['enroll'] == 3:
        signal('EnrollStatus', 'enroll-retry-scan', False)
    elif touches['enroll'] == 6:
        signal('EnrollStatus', 'enroll-completed', True)
        known.append('right-index-finger')
        return lift()
    else:
        signal('EnrollStatus', 'enroll-stage-passed', False)
    lift(lambda: later(enroll))


def verify():
    touches['verify'] += 1
    n = touches['verify']
    match = n != 2 if n <= 4 else mode == 'accepts-all'
    signal('VerifyStatus', 'verify-match' if match else 'verify-no-match', True)
    lift()


def call(_bus, _sender, path, _interface, method, values, answer):
    if method == 'GetDevices':
        return answer.return_value(GLib.Variant('(ao)', ([OTHER, OURS],)))
    assert path == OURS, 'the other sensor was used'
    if method == 'ListEnrolledFingers':
        if not known:
            return answer.return_dbus_error('net.reactivated.Fprint.Error.NoEnrolledPrints', 'none')
        return answer.return_value(GLib.Variant('(as)', (known,)))
    if method == 'DeleteEnrolledFinger':
        known.remove(values.unpack()[0])
        log.write('deleted\n')
    answer.return_value(None)
    if method in ('EnrollStart', 'VerifyStart') and mode != 'no-touch':
        later(enroll if method == 'EnrollStart' else verify)


def get(_bus, _sender, path, _interface, name):
    if name == 'num-enroll-stages':
        return GLib.Variant('i', 5)
    return GLib.Variant('s', 'Virtual device for debugging' if path == OURS else 'Another sensor')


def start(connection, _name):
    global bus
    bus = connection
    bus.register_object('/net/reactivated/Fprint/Manager', node.interfaces[0], call, None, None)
    for path in (OTHER, OURS):
        bus.register_object(path, node.interfaces[1], call, get, None)


Gio.bus_own_name(Gio.BusType.SESSION, 'net.reactivated.Fprint', 0, start, None, None)
GLib.MainLoop().run()
