#!/usr/bin/env python3
"""Tests the setup with a made-up sensor, laptop and system. Needs no sensor, no root and no internet:
  python3 setup/tests/test_setup.py"""
import contextlib
import io
import os
import shutil
import sys
import tempfile
import time
import types
import unittest
import urllib.error
from unittest import mock

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [os.path.dirname(HERE), HERE]

import fake_sensor  # noqa: E402
import fp0081 as guide  # noqa: E402
import laptop  # noqa: E402
import pairing  # noqa: E402
import sensor_programs as programs  # noqa: E402
from validitysensor import tls as tls_module  # noqa: E402
from validitysensor.tls import tls  # noqa: E402
from validitysensor.usb import Usb  # noqa: E402

PARTS = {n: b'\x06' + n.encode() for n in ('init', 'reset', 'write_enable')}
fake_sensor.trust(tls_module)
tls.set_hwkey('Made-up Laptop', 'TEST1234')


class Case(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.folder)
        self.use(time, sleep=lambda s: None)

    def use(self, thing, **changes):
        for name, value in changes.items():
            p = mock.patch.object(thing, name, value)
            p.start()
            self.addCleanup(p.stop)

    def path(self, *names):
        return os.path.join(self.folder, *names)

    def write(self, name, text):
        os.makedirs(os.path.dirname(self.path(name)), exist_ok=True)
        with open(self.path(name), 'w' if isinstance(text, str) else 'wb') as f:
            f.write(text)


class Pairing(Case):
    def sensor(self, **options):
        sensor = fake_sensor.FakeSensor(PARTS, **options)
        self.use(programs, load=PARTS.get)
        self.use(laptop, wait_for_sensor=lambda *a, **k: (1, 5 + sensor.restarts))
        self.use(Usb, cmd=lambda _, b: sensor.cmd(b), open=lambda *a: None)
        return sensor

    def test_a_good_sensor_is_paired_and_gives_its_factory_values(self):
        sensor = self.sensor()
        pairing.pair()
        self.assertEqual(sensor.partitions, 5)
        self.assertEqual(pairing.factory_values(), fake_sensor.FACTORY)

    def test_examining_writes_nothing(self):
        sensor = self.sensor()
        pairing.examine()
        self.assertEqual(sensor.writes(), [PARTS['init']])

    def test_other_sensors_are_never_erased(self):
        for name, options in {'firmware': {'rom': (1, 164, 6, 8, 1, 0x30)}, 'build': {'rom': (1, 165, 6, 7, 1, 0x30)},
                              'small chip': {'chip': (0xc2, 0x20, 2048)}, 'unknown chip': {'chip': (1, 2, 4096)},
                              'kind': {'kind': (0x36, 0x190)}}.items():
            with self.subTest(name):
                sensor = self.sensor(**options)
                before = dict(sensor.flash), sensor.partitions
                for action in (pairing.examine, pairing.pair):
                    self.assertRaises(pairing.Unsupported, action)
                self.assertEqual((sensor.flash, sensor.partitions), before)
                self.assertNotIn(PARTS['reset'], sensor.commands)

    def test_a_fault_at_any_step_can_be_repaired_by_running_it_again(self):
        good = self.sensor()
        pairing.pair()
        for at in range(1, len(good.writes()) + 1):
            with self.subTest(at):
                sensor = self.sensor(fail_at=at)
                for _ in range(2):  # the setup does the same
                    with contextlib.suppress(Exception):
                        pairing.pair()
                    try:
                        values = pairing.factory_values()
                        break
                    except Exception:
                        values = None
                self.assertEqual(values, fake_sensor.FACTORY)
                self.assertEqual(sensor.partitions, 5)

    def test_without_a_serial_number_nothing_is_erased(self):
        sensor = self.sensor()
        key = tls.psk_encryption_key
        del tls.psk_encryption_key
        try:
            self.assertRaises(Exception, pairing.pair)
        finally:
            tls.psk_encryption_key = key
        self.assertEqual(sensor.commands, [])


class Laptop(Case):
    def device(self, name, vendor='06cb', product='0081', removable=None):
        self.use(laptop, USB=self.folder)
        for file, text in {'idVendor': vendor, 'idProduct': product, 'busnum': '1', 'devnum': '7',
                           'authorized': '1', 'removable': removable}.items():
            if text:
                self.write('%s/%s' % (name, file), text + '\n')

    def test_only_this_sensor_inside_the_laptop_counts(self):
        self.device('1-2', product='0082')
        self.device('1-3', removable='removable')
        self.device('1-4', vendor='1234', removable='removable')
        self.device('1-4.1')  # behind a hub that was plugged in
        self.assertEqual(laptop.sensors(), [])
        self.device('1-6', removable='fixed')
        self.assertEqual(laptop.sensors(), [('1-6', 1, 7)])

    def test_power(self):
        self.use(laptop, POWER=self.folder)
        self.assertTrue(laptop.enough_power())  # a computer without a battery
        self.write('BAT0/type', 'Battery')
        self.write('BAT0/capacity', '12')
        self.assertFalse(laptop.enough_power())
        self.write('AC/type', 'Mains')
        self.write('AC/online', '1')
        self.assertTrue(laptop.enough_power())


class Programs(Case):
    def setUp(self):
        super().setUp()
        self.dll = bytes(64) + b'the program     ' + b'the layout      ' + bytes(32)
        self.use(programs, FOLDER=self.path('programs'), PARTS={
            'one': (b'\x06', 0, 16, programs.sha256(b'\x06the program     ').hexdigest()),
            'two': (b'', 80, 16, programs.sha256(b'the layout      ').hexdigest())})

    def test_parts_are_found_at_another_place_too(self):
        self.write('win/Windows/System32/DriverStore/FileRepository/x.inf/' + programs.DLL, self.dll)
        self.assertFalse(programs.complete())
        programs.store(programs.from_file(self.path('win')))
        self.assertTrue(programs.complete())
        self.assertEqual(programs.load('one'), b'\x06the program     ')
        self.assertEqual(os.stat(self.path('programs')).st_mode & 0o777, 0o700)

    def test_wrong_files_are_refused(self):
        self.write('a.dll', self.dll.replace(b'program', b'Program'))
        self.write('b.exe', b'MZ something else')
        for name in ('a.dll', 'b.exe', 'missing.exe', '.'):
            self.assertRaises(programs.NotFound, programs.from_file, self.path(name))
        self.assertFalse(os.path.exists(self.path('programs')))

    def test_a_damaged_file_is_noticed(self):
        programs.store(programs.cut(self.dll))
        self.write('programs/one.bin', b'\x06the prograM     ')
        self.assertFalse(programs.complete())
        self.assertRaises(programs.NotFound, programs.load, 'one')


class Setup(Case):
    """The whole `fp0081 setup` with pretend system programs."""

    def setUp(self):
        super().setUp()
        for name in ('STATE', 'LOGS'):
            self.use(guide, **{name: self.path(name)})
        self.use(guide, BLANK=self.path('STATE/blank'), PROGRAM=self.path('bin/fp0081d'),
                 FPRINTD_CONF=self.path('systemd/fp0081.conf'), language='en')
        self.use(laptop, OLD_UNIT=self.path('old'), sensors=lambda: [('1-6', 1, 7)], enough_power=lambda: True,
                 replug=lambda: True, rivals=lambda: [], active=lambda s: os.path.exists(self.path('active')))
        self.use(os, geteuid=lambda: 0)
        self.use(programs, FOLDER=self.path('STATE/programs'), complete=lambda: True, load=lambda n: b'',
                 capture_command=lambda *a: b'capture')
        self.pairings = []
        self.use(pairing, examine=lambda: None, factory_values=lambda: b'', pair=lambda: (
            self.pairings.append(1), self.write('paired', '')))
        self.write('paired', '')
        self.write('results', '')
        self.answers = []
        self.use(guide, ask=lambda text: self.answers.pop(0) if self.answers else '')
        here = self.folder
        # `results`: exit codes for the next runs of `calibrate`; then it works.
        self.program('fp0081d', '''case $1 in
check) [ -e {0}/paired ] && exit 0; echo "error: the sensor is paired with another computer" >&2; exit 3;;
calibrate) echo "STATE measuring"; code=$(head -1 {0}/results); sed -i 1d {0}/results
  [ -n "$code" ] && exit $code; echo "STATE saved"; echo x > {0}/STATE/blank;;
esac'''.format(here))
        self.program('systemctl', '''echo "$@" >> {0}/calls
case $1 in start|restart) touch {0}/active;; stop) rm -f {0}/active;; show) echo run;; esac'''.format(here))
        self.program('journalctl', '[ -e {0}/broken ] || echo "sensor works, waiting for requests"'.format(here))
        self.program('systemd-inhibit', 'exec sleep 5')
        self.use(os, environ={**os.environ, 'PATH': self.path('bin') + ':' + os.environ['PATH']})

    def program(self, name, text):
        self.write('bin/' + name, '#!/bin/bash\n' + text + '\n')
        os.chmod(self.path('bin', name), 0o755)

    def run_setup(self, action=None):
        out = io.StringIO()
        problem = None
        with contextlib.redirect_stdout(out):
            try:
                (action or guide.set_up)()
            except guide.Problem as e:
                problem = e
                guide.show(e)
        self.text = out.getvalue()
        return problem

    def calls(self):
        with contextlib.suppress(OSError), open(self.path('calls')) as f:
            return f.read()
        return ''

    def has(self, name):
        return os.path.exists(self.path(name))

    def test_everything_works(self):
        self.assertIsNone(self.run_setup())
        self.assertTrue(self.has('STATE/blank') and self.has('STATE/programs/capture.bin') and self.has('active'))
        self.assertIn('enable fp0081d', self.calls())
        self.assertEqual(self.pairings, [])
        calls = self.calls()
        self.assertIsNone(self.run_setup())  # a second time changes nothing and asks nothing
        self.assertIn('Already measured', self.text)
        self.assertGreater(len(self.calls()), len(calls))

    def test_another_laptop_is_not_touched(self):
        for change in ({'sensors': lambda: []}, {'sensors': lambda: [1, 2]}, {'rivals': lambda: ['open-fprintd']}):
            with self.subTest(change), mock.patch.multiple(laptop, **change):
                self.assertIsNotNone(self.run_setup())
                self.assertFalse(self.has('systemd') or self.has('STATE') or self.has('LOGS'))
                self.assertNotIn('stop', self.calls())

    def test_pairing_only_after_a_yes(self):
        os.remove(self.path('paired'))
        for answer in ('', 'n'):
            self.answers = [answer]
            self.assertIn('not changed', str(self.run_setup()))
        self.assertEqual(self.pairings, [])
        self.answers = ['y']
        self.assertIsNone(self.run_setup())
        self.assertEqual(self.pairings, [1])

    def test_no_pairing_of_an_unknown_sensor_or_with_an_empty_battery(self):
        os.remove(self.path('paired'))

        def unknown():
            raise pairing.Unsupported('firmware 9.9')
        with mock.patch.object(pairing, 'examine', unknown):
            self.answers = ['y']
            self.assertIsNotNone(self.run_setup())
            self.assertIn('firmware 9.9', self.text)
        with mock.patch.object(laptop, 'enough_power', lambda: False):
            self.answers = ['y']
            self.assertIn('battery', str(self.run_setup()))
        self.assertEqual(self.pairings, [])

    def test_a_failed_pairing_is_tried_twice_and_explained(self):
        os.remove(self.path('paired'))

        def fail():
            self.pairings.append(1)
            raise OSError('no answer')
        self.answers = ['y']
        with mock.patch.object(pairing, 'pair', fail):
            self.assertIn('not broken', str(self.run_setup()))
        self.assertEqual(self.pairings, [1, 1])

    def test_measuring_is_repeated_with_advice(self):
        self.write('results', '4\n5\n')
        self.assertIsNone(self.run_setup())
        self.assertIn('charger', self.text)
        self.assertTrue(self.has('STATE/blank'))

    def test_a_service_that_does_not_start_is_undone(self):
        self.write('broken', '')
        self.assertIn('does not start', str(self.run_setup()))
        self.assertFalse(self.has('systemd/fp0081.conf') or self.has('active'))
        self.assertNotIn('enable', self.calls())

    def test_a_failed_new_measurement_keeps_the_old_one(self):
        self.assertIsNone(self.run_setup())
        self.write('STATE/blank', 'old')
        self.write('results', '4\n4\n4\n')
        self.assertIsNotNone(self.run_setup(guide.calibrate_again))
        with open(self.path('STATE/blank')) as f:
            self.assertEqual(f.read(), 'old')
        self.assertTrue(self.has('active'))

    def test_without_internet_the_windows_drive_is_used(self):
        got = []

        def offline(*a, **k):
            raise urllib.error.URLError('no network')
        with mock.patch.multiple(programs, complete=lambda: False, store=got.append, windows_drives=lambda: ['/media/w'],
                                 from_file=lambda f: f), mock.patch.object(programs.urllib.request, 'urlopen', offline):
            self.assertIsNone(self.run_setup())
            self.assertEqual(got, ['/media/w'])
            with mock.patch.object(programs, 'windows_drives', lambda: []):
                self.assertIn('missing', str(self.run_setup()))
                self.assertIn(programs.URL, self.text)


class Words(Case):
    def test_both_languages_and_unknown_commands(self):
        for language, word in (('de', 'Zahl'), ('en', 'number')):
            self.use(guide, language=language)
            out = io.StringIO()
            answers = ['9', 'x', '2']
            with contextlib.redirect_stdout(out), mock.patch.object(guide, 'ask', lambda t: answers.pop(0)):
                self.assertEqual(guide.choose(['a', 'b'], ''), 1)
            self.assertIn(word, out.getvalue())
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(guide.main(['nonsense']), 2)
            self.assertEqual(guide.main(['--help']), 0)
            self.assertEqual(guide.main(['--lang']), 2)


if __name__ == '__main__':
    unittest.main()
