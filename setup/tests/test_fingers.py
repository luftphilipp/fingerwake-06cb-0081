#!/usr/bin/env python3
"""Tests adding and testing a finger with a pretend fprintd. Needs python3-gi and a private D-Bus:
  dbus-run-session -- python3 setup/tests/test_fingers.py"""
import contextlib
import io
import os
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import fp0081 as guide  # noqa: E402
from gi.repository import Gio, GLib  # noqa: E402


class Fingers(unittest.TestCase):
    def run_finger(self, mode, log_readable=True):
        """What the user sees when adding the first finger: (result or problem, text, log)."""
        with tempfile.TemporaryDirectory() as folder:
            log = os.path.join(folder, 'log')
            with open(log, 'w') as f:
                f.write('ready\n' if log_readable else '')
            server = subprocess.Popen([sys.executable, os.path.join(HERE, 'fake_fprintd.py'), log, mode])
            bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            for _ in range(100):
                if bus.call_sync('org.freedesktop.DBus', '/', 'org.freedesktop.DBus', 'NameHasOwner',
                                 GLib.Variant('(s)', ('net.reactivated.Fprint',)), None, 0, 1000, None).unpack()[0]:
                    break
                time.sleep(0.05)
            real, sleep = guide.Reader, time.sleep

            class Reader(real):
                def __init__(self):
                    super().__init__(bus, ('tail', '-f', '-n0', '-s', '0.02', log) if log_readable else ('true',), patience=2)
                    self.sees_log = log_readable
            out = io.StringIO()
            try:
                with mock.patch.object(guide, 'Reader', Reader), mock.patch.object(guide, 'ask', lambda t: ''), \
                        mock.patch.object(guide.time, 'sleep', lambda s: sleep(min(s, 0.1))), \
                        mock.patch.object(guide.os, 'geteuid', lambda: 1000), contextlib.redirect_stdout(out):
                    try:
                        result = guide.finger()
                    except guide.Problem as e:
                        result = e
            finally:
                server.kill()
                server.wait()
            with open(log) as f:
                return result, out.getvalue(), f.read()

    def test_good(self):
        result, text, log = self.run_finger('good')
        self.assertIs(result, True, text)
        self.assertNotIn('deleted', log)

    def test_without_the_right_to_read_the_log(self):
        result, text, _ = self.run_finger('good', log_readable=False)
        self.assertIs(result, True, text)

    def test_a_sensor_that_always_sees_a_finger(self):
        self.assertIn('keeps reporting', str(self.run_finger('stuck')[0]))

    def test_nobody_touches(self):
        self.assertIn('No finger', str(self.run_finger('no-touch')[0]))

    def test_pictures_that_never_fit_end_with_advice(self):
        self.assertIn('do not fit', str(self.run_finger('never-fits')[0]))

    def test_a_wrong_finger_that_is_accepted_is_deleted(self):
        result, text, log = self.run_finger('accepts-all')
        self.assertIs(result, False)
        self.assertIn('not secure', text)
        self.assertIn('deleted', log)


if __name__ == '__main__':
    unittest.main()
