#!/usr/bin/python3
"""fp0081: sets up the fingerprint sensor 06cb:0081 and helps when something does not work.

  fp0081            leads through everything that is still missing, then shows a menu
  fp0081 finger     adds a finger and tests it
  fp0081 test       tests a finger that was added
  fp0081 login on   uses the fingerprint for login, sudo and the lock screen ("off" ends that)
  fp0081 doctor     looks for problems and says what helps; changes nothing without asking
  fp0081 calibrate  measures the empty sensor again
  fp0081 windows PATH   takes the sensor's programs from Lenovo's driver file or a Windows drive
  fp0081 remove     removes everything again

Add --lang de or --lang en to choose the language."""
import contextlib
import fcntl
import getpass
import logging
import os
import shutil
import signal
import subprocess
import sys
import time
from collections import deque

sys.dont_write_bytecode = True
import laptop  # noqa: E402

STATE = '/var/lib/fp0081'
LOGS = '/var/log/fp0081'
BLANK = STATE + '/blank'
SERVICE = 'fp0081d'
PROGRAM = '/usr/libexec/fp0081d'
FPRINTD_CONF = '/etc/systemd/system/fprintd.service.d/fp0081.conf'
CONF = """# Written by fp0081; removed together with the package.
[Service]
# libfprint's virtual device, fed by fp0081d. The folder is root-only (0700): whoever can write to
# this socket can report a finger.
Environment=FP_VIRTUAL_DEVICE=/run/fprintd-0081/sock
Environment=FP_VIRTUAL_DEVICE_HOT_SECONDS=-1
RuntimeDirectory=fprintd-0081
RuntimeDirectoryMode=0700
"""
VIRTUAL = 'Virtual device for debugging'
FPRINT = 'net.reactivated.Fprint'
DEVICE = FPRINT + '.Device'
FINGERS = [('right-index-finger', 'rechter Zeigefinger', 'right index finger'),
           ('left-index-finger', 'linker Zeigefinger', 'left index finger'),
           ('right-thumb', 'rechter Daumen', 'right thumb'),
           ('left-thumb', 'linker Daumen', 'left thumb'),
           ('right-middle-finger', 'rechter Mittelfinger', 'right middle finger'),
           ('left-middle-finger', 'linker Mittelfinger', 'left middle finger')]
OWN_TESTS = OTHER_TESTS = 4

language = 'en'
colours = sys.stdout.isatty() and 'NO_COLOR' not in os.environ
symbols = (sys.stdout.encoding or '').lower().replace('-', '') == 'utf8'


def t(german, english):
    return german if language == 'de' else english


class Problem(Exception):
    """Something the user should know, and what helps."""

    def __init__(self, text, *helps):
        super().__init__(text)
        self.helps = helps


# --- talking to the user ---

def paint(code, text):
    return '\033[%sm%s\033[0m' % (code, text) if colours else text


def say(text=''):
    print(text, flush=True)


def good(text):
    say(paint('32', ('✓ ' if symbols else 'OK ') + text))


def bad(text):
    say(paint('31', ('✗ ' if symbols else '!! ') + text))


def hint(text):
    say(paint('33', '  ' + ('→ ' if symbols else '-> ') + text))


def title(text):
    say('\n' + paint('1', text))


def ask(text):
    try:
        return input(paint('1', text) + ' ').strip()
    except EOFError:
        raise KeyboardInterrupt


def yes(question, default=True):
    options = t('[J/n]', '[Y/n]') if default else t('[j/N]', '[y/N]')
    while True:
        answer = ask('%s %s' % (question, options)).lower()
        if not answer:
            return default
        if answer[0] in 'jyn':
            return answer[0] != 'n'


def choose(options, question):
    for n, option in enumerate(options, 1):
        say('  %d  %s' % (n, option))
    while True:
        answer = ask(question)
        if answer == '':
            return 0
        if answer.isdigit() and 1 <= int(answer) <= len(options):
            return int(answer) - 1
        hint(t('Bitte eine Zahl von 1 bis %d.', 'Please type a number from 1 to %d.') % len(options))


def bar(done, total):
    full, empty = ('●', '○') if symbols else ('#', '.')
    return paint('36', full * done + empty * (total - done))


def show(problem):
    bad(str(problem))
    for h in problem.helps:
        hint(h)


def quiet(*command):
    """The exit code; the output is thrown away."""
    try:
        return subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
    except OSError:
        return 127


def output(*command):
    try:
        return subprocess.run(command, capture_output=True, text=True, errors='replace').stdout
    except OSError:
        return ''


def as_root(*arguments):
    """Runs this program again with sudo."""
    command = ['sudo', os.path.realpath(__file__), *arguments, '--lang', language]
    return subprocess.run(command).returncode == 0


# --- setup (root) ---

def set_up(windows=None):
    if os.geteuid() != 0:
        raise Problem(t('Dafür sind Administrator-Rechte nötig.', 'This needs administrator rights.'),
                      'sudo fp0081 setup')
    title(t('1/4  Laptop prüfen', '1/4  Checking the laptop'))
    check_laptop()  # before anything is written, not even a folder
    os.makedirs(LOGS, mode=0o700, exist_ok=True)
    os.makedirs(STATE, mode=0o700, exist_ok=True)
    logging.basicConfig(filename=LOGS + '/setup.log', level=logging.INFO, format='%(asctime)s %(message)s')
    with open(LOGS + '/setup.lock', 'w') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Problem(t('Die Einrichtung läuft schon in einem anderen Fenster.',
                            'The setup is already running in another window.'))
        set_up_steps(windows)


def set_up_steps(windows):
    was_active = laptop.active(SERVICE)
    had_conf = os.path.exists(FPRINTD_CONF)
    finished = False
    quiet('systemctl', 'stop', SERVICE)
    try:
        get_programs(windows)
        title(t('2/4  Mit dem Sensor verbinden', '2/4  Connecting to the sensor'))
        connect()
        title(t('3/4  Leeren Sensor messen', '3/4  Measuring the empty sensor'))
        build_capture()
        if os.path.exists(BLANK):
            good(t('Schon gemessen.', 'Already measured.'))
        else:
            calibrate()
        title(t('4/4  Dienst starten', '4/4  Starting the service'))
        start_service()
        finished = True
    finally:
        if not finished:
            if not had_conf and os.path.exists(FPRINTD_CONF):
                os.remove(FPRINTD_CONF)
                quiet('systemctl', 'daemon-reload')
                quiet('systemctl', 'try-restart', 'fprintd')
            if was_active:
                quiet('systemctl', 'start', SERVICE)
    good(t('Der Sensor ist eingerichtet und startet ab jetzt mit dem Laptop.',
           'The sensor is set up and from now on starts with the laptop.'))


def check_laptop():
    found = laptop.sensors()
    if not found:
        raise Problem(
            t('Dieser Laptop hat keinen Sensor 06cb:0081. Es wurde nichts geändert.',
              'This laptop has no sensor 06cb:0081. Nothing was changed.'),
            t('Ist der Fingerabdruck-Leser im BIOS eingeschaltet?', 'Is the fingerprint reader switched on in the BIOS?'),
            t('Schalte den Laptop ganz aus und wieder an, dann versuche es noch einmal.',
              'Switch the laptop off completely and on again, then try once more.'))
    if len(found) > 1:
        raise Problem(t('Es sind mehrere solche Sensoren da. Es wurde nichts geändert.',
                        'There is more than one such sensor. Nothing was changed.'))
    others = laptop.rivals()
    if others:
        raise Problem(t('Ein anderes Fingerabdruck-Programm läuft: ', 'Another fingerprint program is running: ')
                      + ', '.join(others),
                      t('Beide zusammen gehen nicht. Beenden mit: ', 'They cannot work together. Stop it with: ')
                      + 'sudo systemctl disable --now ' + ' '.join(others))
    if os.path.exists(laptop.OLD_UNIT):
        raise Problem(t('Eine ältere, von Hand gemachte Installation ist noch da: ',
                        'An older installation by hand is still there: ') + laptop.OLD_UNIT,
                      t('Entferne sie zuerst mit ihrem eigenen uninstall.sh.', 'Remove it first with its own uninstall.sh.'))
    good(t('Sensor 06cb:0081 gefunden.', 'Sensor 06cb:0081 found.'))


def get_programs(windows=None):
    import sensor_programs as programs
    if programs.complete() and not windows:
        return
    if windows:
        sources = [(windows, lambda: programs.from_file(windows))]
    else:
        say(t('Der Sensor braucht Programme von Synaptics. Sie kommen aus dem Windows-Treiber von Lenovo\n'
              '(4 MB). Er wird nur ausgepackt, nicht gestartet.',
              'The sensor needs programs from Synaptics. They come from Lenovo\'s Windows driver (4 MB).\n'
              'It is only unpacked, never run.'))
        sources = [('Lenovo', programs.from_lenovo)] * 2
        sources += [(d, lambda d=d: programs.from_file(d)) for d in programs.windows_drives()]
    for name, get in sources:
        try:
            programs.store(get())
            good(t('Programme geholt und geprüft: ', 'Programs fetched and checked: ') + name)
            return
        except programs.NotFound as e:
            logging.info('%s: %s', name, e)
            hint('%s: %s' % (name, e))
    raise Problem(
        t('Die Programme für den Sensor fehlen noch.', 'The programs for the sensor are still missing.'),
        t('Prüfe die Internet-Verbindung und starte noch einmal.', 'Check the internet connection and start again.'),
        t('Oder lade die Datei selbst herunter: ', 'Or download the file yourself: ') + programs.URL,
        t('und dann: ', 'and then: ') + 'fp0081 windows ' + t('DATEI', 'FILE'),
        t('Oder öffne deine Windows-Festplatte im Dateimanager und starte noch einmal.',
          'Or open your Windows drive in the file manager and start again.'))


def check_pairing():
    """0: works, 3: not paired with this Linux, anything else: an error."""
    for attempt in range(3):
        result = subprocess.run([PROGRAM, 'check'], capture_output=True, text=True)
        logging.info('check: %d %s', result.returncode, result.stderr.strip())
        if result.returncode in (0, 3):
            break
        if attempt == 0:
            hint(t('Der Sensor antwortet nicht. Ich starte ihn neu ...', 'The sensor does not answer. Restarting it ...'))
            laptop.replug()
        time.sleep(2)
    return result.returncode, result.stderr.strip().splitlines()[-1:]


def connect():
    code, text = check_pairing()
    if code == 0:
        good(t('Der Sensor ist mit diesem Laptop gekoppelt.', 'The sensor is paired with this laptop.'))
        return
    if code != 3:
        raise Problem(t('Der Sensor antwortet nicht richtig. Er wurde nicht verändert.',
                        'The sensor does not answer properly. It was not changed.'),
                      *text,
                      t('Schalte den Laptop ganz aus (nicht nur neu starten), warte 10 Sekunden und versuche es noch einmal.',
                        'Switch the laptop off completely (not just a restart), wait 10 seconds and try again.'))
    import pairing
    try:
        pairing.examine()
    except pairing.Unsupported as e:
        raise Problem(t('Dein Sensor ist eine andere Variante als die getestete. Er wurde nicht verändert.',
                        'Your sensor is another variant than the tested one. It was not changed.'),
                      str(e), t('Bitte melde diese Zeile dem Projekt, dann kann es ergänzt werden.',
                                'Please report this line to the project, so that it can be added.'))
    except Exception as e:
        raise Problem(t('Der Sensor konnte nicht geprüft werden. Er wurde nicht verändert.',
                        'The sensor could not be examined. It was not changed.'), str(e))
    say(t('Der Sensor muss einmal mit diesem Linux gekoppelt werden.', 'The sensor must be paired with this Linux once.'))
    hint(t('Dabei wird gelöscht, was jetzt im Sensor gespeichert ist.', 'This erases what is stored in the sensor now.'))
    hint(t('Falls du auch Windows nutzt: Dort geht die Anmeldung per Finger erst wieder, wenn du sie neu\n'
           '    einrichtest. Danach muss Linux wieder neu gekoppelt werden.',
           'If you also use Windows: fingerprint login there stops until you set it up again, and after\n'
           '    that Linux must be paired again.'))
    hint(t('Es dauert etwa 20 Sekunden. Laptop dabei bitte nicht ausschalten oder zuklappen.',
           'It takes about 20 seconds. Please do not switch off or close the laptop meanwhile.'))
    if not yes(t('Jetzt koppeln?', 'Pair it now?'), default=False):
        raise Problem(t('Abgebrochen. Der Sensor wurde nicht verändert.', 'Stopped. The sensor was not changed.'))
    if not laptop.enough_power():
        raise Problem(t('Der Akku ist zu leer. Bitte das Ladegerät anschließen.', 'The battery is too low. Please plug in the charger.'))
    for _ in range(2):
        say(t('Koppeln läuft ...', 'Pairing ...'))
        try:
            uninterrupted(pairing.pair)
        except Exception as e:
            logging.exception('pairing failed')
            text = [str(e)]
        code, more = check_pairing()
        if code == 0:
            good(t('Gekoppelt.', 'Paired.'))
            return
        text = more or text
    raise Problem(t('Das Koppeln hat nicht geklappt. Der Sensor ist gerade nicht gekoppelt, aber nicht kaputt.',
                    'The pairing did not work. The sensor is not paired now, but it is not broken.'),
                  *text,
                  t('Schalte den Laptop ganz aus, warte 10 Sekunden und starte dann noch einmal: fp0081',
                    'Switch the laptop off completely, wait 10 seconds and then start again: fp0081'))


def uninterrupted(action):
    """Ctrl+C, a closed window or a closed lid must not stop this halfway."""
    names = (signal.SIGINT, signal.SIGHUP, signal.SIGTERM)
    before = [signal.signal(s, signal.SIG_IGN) for s in names]
    awake = None
    if shutil.which('systemd-inhibit'):
        awake = subprocess.Popen(['systemd-inhibit', '--what=sleep:shutdown:handle-lid-switch', '--who=fp0081',
                                  '--why=Pairing the fingerprint sensor', '--mode=block', 'sleep', '180'],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        action()
    finally:
        if awake:
            awake.terminate()
            awake.wait()
        for s, old in zip(names, before):
            signal.signal(s, old)


def build_capture():
    import sensor_programs as programs
    if os.path.exists(programs.path('capture')):
        return
    import pairing
    problem = None
    for _ in range(3):
        try:
            factory = pairing.factory_values()
            programs.save('capture', programs.capture_command(programs.load('layout'), programs.load('rx_line'), factory))
            break
        except Exception as e:
            logging.warning('factory values: %r', e)
            problem = e
            time.sleep(3)
    else:
        raise Problem(t('Die Werkswerte des Sensors sind nicht lesbar.', "The sensor's factory values cannot be read."), str(problem))
    if os.path.exists(BLANK):  # it belongs to the old command
        os.remove(BLANK)


def calibrate():
    say(t('Dafür brauche ich kurz deine Hilfe.', 'I need your help for a moment.'))
    ask(t('Nimm den Finger WEG vom Sensor und drücke Enter:', 'Take your finger OFF the sensor and press Enter:'))
    texts = {'measuring': t('Messe den leeren Sensor, bitte nicht berühren ...', 'Measuring the empty sensor, please do not touch it ...'),
             'put': t('Jetzt einen Finger AUFLEGEN und liegen lassen ...', 'Now put a finger ON the sensor and keep it there ...'),
             'lift': t('Gut! Jetzt den Finger ganz ABHEBEN ...', 'Good! Now LIFT the finger completely ...'),
             'saved': ''}
    for attempt in range(3):
        last = None
        with subprocess.Popen([PROGRAM, 'calibrate'], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as p:
            for line in p.stdout:
                logging.info('calibrate: %s', line.rstrip())
                if line.startswith('STATE '):
                    last = line.split()[1]
                    if texts.get(last):
                        say(paint('1', '  ' + texts[last]))
        if p.returncode == 0:
            good(t('Gemessen.', 'Measured.'))
            return
        if p.returncode == 4:
            bad(t('Der Sensor ist unruhig.', 'The sensor is not steady.'))
            hint(t('Wische ihn mit einem trockenen Tuch ab.', 'Wipe it with a dry cloth.'))
            hint(t('Ziehe das Ladegerät ab, es kann stören.', 'Unplug the charger, it can disturb the sensor.'))
        elif last == 'put':
            bad(t('Ich habe keinen Finger gesehen.', 'I did not see a finger.'))
            hint(t('Lege ihn so auf, dass er den ganzen Sensor bedeckt.', 'Cover the whole sensor with it.'))
        elif last == 'lift':
            bad(t('Der Sensor sieht immer noch einen Finger.', 'The sensor still sees a finger.'))
            hint(t('Vielleicht lag beim Messen schon einer drauf.', 'Maybe there was one on it during the measurement.'))
        else:
            bad(t('Das Messen hat nicht geklappt.', 'The measurement did not work.'))
            laptop.replug()
        if attempt < 2:
            ask(t('Finger WEG und Enter für einen neuen Versuch:', 'Finger OFF and Enter to try again:'))
    raise Problem(t('Der leere Sensor ließ sich nicht messen.', 'The empty sensor could not be measured.'),
                  t('Schalte den Laptop ganz aus und wieder an und starte noch einmal: fp0081',
                    'Switch the laptop off and on again and start once more: fp0081'),
                  t('Einzelheiten: ', 'Details: ') + 'sudo cat %s/setup.log' % LOGS)


def start_service():
    os.makedirs(os.path.dirname(FPRINTD_CONF), exist_ok=True)
    with open(FPRINTD_CONF, 'w') as f:
        f.write(CONF)
    quiet('systemctl', 'daemon-reload')
    quiet('systemctl', 'try-restart', 'fprintd')
    quiet('systemctl', 'reset-failed', SERVICE)
    quiet('systemctl', 'restart', SERVICE)
    run = output('systemctl', 'show', '-p', 'InvocationID', '--value', SERVICE).strip()
    for _ in range(40):
        if 'sensor works' in output('journalctl', '-o', 'cat', '_SYSTEMD_INVOCATION_ID=' + run):
            quiet('systemctl', 'enable', SERVICE)
            good(t('Der Dienst läuft.', 'The service is running.'))
            return
        time.sleep(0.5)
    quiet('systemctl', 'stop', SERVICE)
    raise Problem(t('Der Dienst startet nicht.', 'The service does not start.'),
                  *output('journalctl', '-o', 'cat', '-n', '3', '-u', SERVICE).splitlines())


def calibrate_again():
    laptop_ok = laptop.sensors()
    if not laptop_ok:
        check_laptop()
    if os.path.exists(BLANK):
        os.replace(BLANK, BLANK + '.old')
    try:
        set_up()
    except BaseException:
        if not os.path.exists(BLANK) and os.path.exists(BLANK + '.old'):
            os.replace(BLANK + '.old', BLANK)
            quiet('systemctl', 'restart', SERVICE)
        raise
    if os.path.exists(BLANK + '.old'):
        os.remove(BLANK + '.old')


# --- fingers (normal user) ---

class Reader:
    """The sensor as fprintd shows it."""

    def __init__(self, bus=None, journal=('journalctl', '-f', '-n0', '-o', 'cat', '-u', SERVICE), patience=60):
        try:
            from gi.repository import Gio, GLib
        except ImportError:
            raise Problem(t('Es fehlt ein Paket.', 'A package is missing.'), 'sudo apt install python3-gi')
        self.Gio, self.GLib, self.patience = Gio, GLib, patience
        try:
            self.bus = bus or Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
        except GLib.Error as e:
            raise Problem(t('Der System-Bus D-Bus ist nicht erreichbar.', 'The system bus D-Bus cannot be reached.'), e.message)
        self.events = deque()
        self.path = self.find()
        self.bus.signal_subscribe(FPRINT, DEVICE, None, self.path, None, Gio.DBusSignalFlags.NONE, self._signal)
        # Only the log of the service says when the finger is lifted. Not every user may read it.
        self.journal = subprocess.Popen(journal, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.sees_log = bool(output(*[a for a in journal if a not in ('-f', '-n0')], '-q', '-n1').strip())
        os.set_blocking(self.journal.stdout.fileno(), False)
        self.rest = b''
        GLib.io_add_watch(self.journal.stdout.fileno(), GLib.PRIORITY_DEFAULT,
                          GLib.IOCondition.IN | GLib.IOCondition.HUP, self._line)

    def close(self):
        self.journal.terminate()

    def find(self):
        """The path of our sensor. The laptop may have another one too."""
        try:
            for path in self.call('/net/reactivated/Fprint/Manager', FPRINT + '.Manager', 'GetDevices')[0]:
                if self.get(path, 'name') == VIRTUAL:
                    return path
        except self.GLib.Error as e:
            raise Problem(t('fprintd antwortet nicht.', 'fprintd does not answer.'), e.message, 'fp0081 doctor')
        raise Problem(t('fprintd sieht den Sensor nicht.', 'fprintd does not see the sensor.'), 'fp0081 doctor')

    def get(self, path, name):
        return self.call(path, 'org.freedesktop.DBus.Properties', 'Get', self.GLib.Variant('(ss)', (DEVICE, name)))[0]

    def call(self, path, interface, method, values=None):
        return self.bus.call_sync(FPRINT, path, interface, method, values, None,
                                  self.Gio.DBusCallFlags.ALLOW_INTERACTIVE_AUTHORIZATION, 120000, None).unpack()

    def device(self, method, *text):
        values = self.GLib.Variant('(%s)' % ('s' * len(text)), text) if text else None
        return self.call(self.path, DEVICE, method, values)

    def _signal(self, _bus, _sender, _path, _interface, name, values):
        if name in ('EnrollStatus', 'VerifyStatus'):
            self.events.append((name, *values.unpack()))

    def _line(self, fd, _condition):
        try:
            data = os.read(fd, 65536)
        except BlockingIOError:
            return True
        if not data:
            return False
        *lines, self.rest = (self.rest + data).split(b'\n')
        for line in lines:
            if line == b'finger lifted':
                self.events.append(('lifted',))
            elif line.startswith(b'error:'):
                self.events.append(('error', line.decode(errors='replace')))
        return True

    def wait(self, kind, seconds):
        """The next event of this kind, or None when the time is over."""
        context, end = self.GLib.MainContext.default(), time.monotonic() + seconds
        while time.monotonic() < end:
            while self.events:
                event = self.events.popleft()
                if event[0] == 'error':
                    raise Problem(t('Der Dienst meldet: ', 'The service says: ') + event[1], 'fp0081 doctor')
                if event[0] == kind:
                    return event
            if not context.iteration(False):
                time.sleep(0.02)
        return None

    def touch(self, kind):
        event = self.wait(kind, self.patience)
        if event is None:
            raise Problem(t('Es kam kein Finger an.', 'No finger came.'), 'fp0081 doctor')
        return event[1], event[2]

    def lifted(self, running):
        """Waits until the finger is off the sensor. `running`: the request to fprintd goes on."""
        say(t('  Jetzt ABHEBEN ...', '  Now LIFT it ...'))
        if not self.sees_log:
            time.sleep(1.5)
            return
        for _ in range(4 if running else 1):
            if self.wait('lifted', self.patience / 12 if running else 6):
                return
            hint(t('Der Finger liegt noch drauf, bitte ganz abheben.', 'The finger is still there, please lift it completely.'))
        if running:
            raise Problem(t('Der Sensor meldet dauerhaft einen Finger.', 'The sensor keeps reporting a finger.'),
                          t('Miss den leeren Sensor neu: ', 'Measure the empty sensor again: ') + 'fp0081 calibrate')
        time.sleep(2)

    def enrolled(self):
        try:
            return self.device('ListEnrolledFingers', getpass.getuser())[0]
        except self.GLib.Error as e:
            if 'NoEnrolledPrints' in str(e):
                return []
            raise

    def enroll(self, finger):
        total = self.get(self.path, 'num-enroll-stages')
        self.events.clear()
        self.device('EnrollStart', finger)
        done = misses = 0
        try:
            while True:
                say('\n%s  %s' % (bar(done, total), paint('1', t('Finger AUFLEGEN und liegen lassen', 'Put your finger ON the sensor and keep it there'))))
                result, over = self.touch('EnrollStatus')
                if result == 'enroll-completed':
                    say('\n' + bar(total, total))
                    break
                if over:
                    raise Problem(t('Das Anlernen ist fehlgeschlagen: ', 'Adding the finger failed: ') + result)
                if result == 'enroll-stage-passed':
                    done, misses = min(done + 1, total - 1), 0
                    good(t('Gut!', 'Good!'))
                else:
                    misses += 1
                    if misses == 8:
                        raise Problem(t('Die Aufnahmen passen nicht zusammen.', 'The pictures do not fit together.'),
                                      t('Bitte neu starten und immer dieselbe Stelle des Fingers auflegen.',
                                        'Please start again and always use the same part of the finger.'))
                    hint(t('Passt noch nicht. Bitte dieselbe Stelle des Fingers auflegen, trocken und flach.',
                           'Not yet. Please use the same part of the finger, dry and flat.'))
                self.lifted(True)
        finally:
            self.device('EnrollStop')
        self.lifted(False)

    def verify(self, finger):
        self.events.clear()
        self.device('VerifyStart', finger)
        try:
            while True:
                result, over = self.touch('VerifyStatus')
                if result in ('verify-match', 'verify-no-match'):
                    return result == 'verify-match'
                if over:
                    raise Problem(t('Die Prüfung ist fehlgeschlagen: ', 'The check failed: ') + result)
                hint(t('Zu schwach. Abheben und noch einmal auflegen.', 'Too weak. Lift it and touch again.'))
        finally:
            self.device('VerifyStop')

    def test(self, finger, name):
        """How often it was right: (own finger recognised, others refused)."""
        counts = []
        for own, number in ((True, OWN_TESTS), (False, OTHER_TESTS)):
            title(t('Test: %s wird erkannt', 'Test: %s is recognised') % name if own else
                  t('Test: andere Finger werden abgelehnt', 'Test: other fingers are refused'))
            right = 0
            for n in range(number):
                say('\n%s  %s' % (bar(n, number), paint('1', t('%s auflegen', 'Put on: %s') % name if own else
                                                         t('Einen ANDEREN Finger auflegen, jedes Mal einen neuen',
                                                           'Put on ANOTHER finger, a new one each time'))))
                known = self.verify(finger)
                right += known == own
                (good if known == own else bad)(t('Erkannt', 'Recognised') if known else t('Nicht erkannt', 'Not recognised'))
                self.lifted(False)
            counts.append(right)
        return counts


def finger(add=True):
    """Adds and tests a finger. True if the test was good."""
    if os.geteuid() == 0:
        raise Problem(t('Bitte ohne sudo starten, sonst wird der Finger für root angelernt.',
                        'Please start this without sudo, or the finger is added for root.'))
    reader = Reader()
    try:
        known = reader.enrolled()
        fingers = FINGERS if add else [f for f in FINGERS if f[0] in known]
        if not fingers:
            raise Problem(t('Es ist noch kein Finger angelernt.', 'No finger was added yet.'), 'fp0081 finger')
        names = [t(f[1], f[2]) for f in fingers]
        if len(fingers) > 1:
            title(t('Welcher Finger?', 'Which finger?'))
        n = 0 if len(fingers) == 1 else choose([name + (t(' (schon angelernt)', ' (already added)') if add and f[0] in known else '')
                    for name, f in zip(names, fingers)], t('Zahl (Enter = 1):', 'Number (Enter = 1):'))
        name, code = names[n], fingers[n][0]
        reader.device('Claim', '')
        try:
            if add and code in known:
                if not yes(t('Diesen Finger löschen und neu anlernen?', 'Delete this finger and add it again?')):
                    return False
                reader.device('DeleteEnrolledFinger', code)
            if add:
                reader.enroll(code)
                time.sleep(2.5)  # the service saves the finger right after this
            own, others = reader.test(code, name)
            say()
            if others < OTHER_TESTS:
                bad(t('Ein fremder Finger wurde angenommen. Das ist nicht sicher!', 'A wrong finger was accepted. This is not secure!'))
                reader.device('DeleteEnrolledFinger', code)
                hint(t('Ich habe den Finger wieder gelöscht. Miss den Sensor neu und lerne ihn dann neu an:',
                       'I deleted the finger again. Measure the sensor again, then add the finger again:') + ' fp0081 calibrate')
                return False
            if own < OWN_TESTS - 1:
                bad(t('Dein Finger wurde nur %d von %d Mal erkannt.', 'Your finger was recognised only %d of %d times.') % (own, OWN_TESTS))
                hint(t('Lerne ihn noch einmal an, mit der Mitte der Fingerkuppe: ', 'Add it again, with the middle of the fingertip: ') + 'fp0081 finger')
                return False
            good(t('Geschafft! Dein Finger wird erkannt, andere werden abgelehnt.', 'Done! Your finger is recognised, others are refused.'))
            return True
        finally:
            reader.device('Release')
    except reader.GLib.Error as e:
        if 'PermissionDenied' in str(e):
            raise Problem(t('Keine Berechtigung.', 'No permission.'),
                          t('Gib das Passwort ein, wenn danach gefragt wird.', 'Type your password when you are asked for it.'))
        if 'AlreadyInUse' in str(e):
            raise Problem(t('Ein anderes Programm benutzt den Sensor gerade.', 'Another program is using the sensor.'),
                          t('Schließe andere Fingerabdruck-Fenster und Passwort-Abfragen.', 'Close other fingerprint windows and password prompts.'))
        raise Problem(t('Fehler von fprintd: ', 'Error from fprintd: ') + e.message, 'fp0081 doctor')
    finally:
        reader.close()


# --- login (normal user) ---

def login_active():
    for file in ('/etc/pam.d/common-auth', '/etc/pam.d/system-auth'):
        try:
            with open(file) as f:
                return any('pam_fprintd' in line and not line.lstrip().startswith('#') for line in f)
        except OSError:
            pass
    return False


def login(on):
    if on == login_active():
        good(t('Das ist schon so eingestellt.', 'It is already set like that.'))
        return
    if on:
        title(t('Mit dem Finger anmelden', 'Log in with your finger'))
        say(t('Gilt für Anmeldung, Sperrbildschirm und sudo. Dein Passwort funktioniert immer weiter.',
              'For login, the lock screen and sudo. Your password always keeps working.'))
        hint(t('Bequem, aber schwächer als ein gutes Passwort. Dieser Treiber ist wenig getestet.',
               'Convenient, but weaker than a good password. This driver has had little testing.'))
        if not yes(t('Einschalten?', 'Switch it on?'), default=False):
            return
    if shutil.which('fingwit'):  # Linux Mint: also takes care of the keyring and encrypted homes
        hint(t('Linux Mint hat dafür ein eigenes Fenster. Ich öffne es. Dort gibt es den Schalter dafür.',
               'Linux Mint has its own window for this. I am opening it. The switch is there.'))
        subprocess.Popen(['fingwit'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        return
    if shutil.which('pam-auth-update'):
        if on and not os.path.exists('/usr/share/pam-configs/fprintd'):
            subprocess.run(['sudo', 'apt-get', 'install', 'libpam-fprintd'])
        switch = lambda way: subprocess.run(['sudo', 'pam-auth-update', way, 'fprintd']).returncode == 0  # noqa: E731
        done = switch('--enable' if on else '--disable')
        if done and on:
            say(t('Kurzer Test: Lege den Finger auf, oder warte und gib dein Passwort ein.',
                  'A short test: touch the sensor, or wait and type your password.'))
            # -k with a command ignores the remembered password but keeps it, so it can still be undone.
            if subprocess.run(['sudo', '-k', 'true']).returncode != 0:
                switch('--disable')
                raise Problem(t('Der Test ging nicht. Ich habe es wieder ausgeschaltet.', 'The test failed. I switched it off again.'))
    elif shutil.which('authselect'):
        done = subprocess.run(['sudo', 'authselect', 'enable-feature' if on else 'disable-feature', 'with-fingerprint']).returncode == 0
    else:
        raise Problem(t('Dieses Linux kenne ich nicht. Richte pam_fprintd bitte von Hand ein.',
                        'I do not know this Linux. Please set up pam_fprintd by hand.'))
    if not done:
        raise Problem(t('Das hat nicht geklappt. Es wurde nichts umgestellt.', 'That did not work. Nothing was switched.'))
    good(t('Eingeschaltet. Ausschalten: ', 'Switched on. To switch it off: ') + 'fp0081 login off' if on else t('Ausgeschaltet.', 'Switched off.'))


# --- help ---

def last_error():
    lines = output('journalctl', '-b', '-o', 'cat', '-n', '30', '-u', SERVICE).splitlines()
    for line in reversed(lines):
        if 'sensor works' in line:
            return ''
        if line.startswith('error:'):
            return line
    return ''


def checks():
    """Each check: (is it good, what was checked, what helps ...). Later ones need the earlier ones."""
    yield (bool(laptop.sensors()), t('Sensor 06cb:0081 im Laptop', 'Sensor 06cb:0081 in the laptop'),
           t('Im BIOS einschalten, oder den Laptop ganz aus- und wieder einschalten.',
             'Switch it on in the BIOS, or switch the laptop off completely and on again.'))
    others = laptop.rivals()
    yield (not others, t('Kein anderes Fingerabdruck-Programm', 'No other fingerprint program'),
           'sudo systemctl disable --now ' + ' '.join(others))
    yield (not os.path.exists(laptop.OLD_UNIT), t('Keine alte Installation von Hand', 'No old installation by hand'),
           t('Entfernen mit deren uninstall.sh', 'Remove it with its uninstall.sh'))
    yield os.path.exists(FPRINTD_CONF), t('Einrichtung gemacht', 'Setup done'), 'fp0081'
    error = last_error()
    helps = [error] if error else []
    if 'another computer' in error or 'not paired' in error:
        helps.append(t('Vielleicht hat Windows den Sensor neu gekoppelt. Neu einrichten: ', 'Maybe Windows has paired the sensor again. Set it up again: ') + 'fp0081')
    elif 'in use' in error:
        helps.append(t('Ein anderes Programm benutzt den Sensor, vielleicht eine virtuelle Maschine.', 'Another program is using the sensor, maybe a virtual machine.'))
    else:
        helps.append(t('Neu einrichten: ', 'Set it up again: ') + 'fp0081')
    yield laptop.active(SERVICE) and not error, t('Dienst läuft', 'Service is running'), *helps
    try:
        reader = Reader(journal=('true',))
    except Problem as e:
        yield (False, str(e), t('Neu starten: ', 'Restart it: ') + 'sudo systemctl restart fprintd',
               t('Sonst fehlt deinem libfprint vielleicht das "virtual device".', 'Otherwise your libfprint may lack the "virtual device".'))
        return
    yield True, t('fprintd sieht den Sensor', 'fprintd sees the sensor')
    try:
        known = reader.enrolled()
    except reader.GLib.Error:
        known = []
    yield bool(known), t('Angelernte Finger: %d', 'Added fingers: %d') % len(known), 'fp0081 finger'


def doctor():
    title(t('Ich sehe nach (ändert nichts) ...', 'Having a look (changes nothing) ...'))
    broken = 0
    for ok, text, *helps in checks():
        (good if ok else bad)(text)
        if not ok:
            broken += 1
            for h in helps:
                hint(h)
    say('  ' + t('Anmeldung mit dem Finger: ', 'Login with the finger: ') + (t('an', 'on') if login_active() else t('aus', 'off')))
    if 'has changed' in output('journalctl', '-b', '-o', 'cat', '-n', '30', '-u', SERVICE):
        hint(t('Der leere Sensor sieht anders aus als früher. Neu messen: ', 'The empty sensor looks different from before. Measure it again: ') + 'fp0081 calibrate')
    if not broken:
        good(t('Alles in Ordnung.', 'Everything is fine.'))
    return not broken


def remove():
    title(t('Alles entfernen', 'Remove everything'))
    say(t('Löscht den Dienst, die angelernten Finger und die Anmeldung per Finger. Dein Passwort bleibt.\n'
          'Der Sensor bleibt gekoppelt; Windows kann ihn einfach neu einrichten.',
          'Deletes the service, the added fingers and the fingerprint login. Your password stays.\n'
          'The sensor stays paired; Windows can simply set it up again.'))
    if not yes(t('Wirklich entfernen?', 'Really remove it?'), default=False):
        return
    if login_active() and shutil.which('pam-auth-update'):
        for profile in ('fprintd', 'fingwit'):
            if os.path.exists('/usr/share/pam-configs/' + profile):
                subprocess.run(['sudo', 'pam-auth-update', '--disable', profile])
        if login_active():
            raise Problem(t('Die Anmeldung per Finger ist noch an. Es wurde nichts entfernt.', 'Fingerprint login is still on. Nothing was removed.'))
    quiet('fprintd-delete', getpass.getuser())
    if subprocess.run(['sudo', 'apt-get', 'purge', '-y', 'fp0081d']).returncode == 0:
        good(t('Entfernt.', 'Removed.'))


def guide():
    say(paint('1', t('Fingerabdruck-Sensor 06cb:0081', 'Fingerprint sensor 06cb:0081')) + t('  (Abbrechen: Strg+C)', '  (stop: Ctrl+C)'))
    if not laptop.sensors():
        check_laptop()
    if not os.path.exists(FPRINTD_CONF) or not laptop.active(SERVICE) or last_error():
        say(t('Ich richte jetzt den Sensor ein. Dafür brauche ich einmal dein Passwort.', 'I will set up the sensor now. This needs your password once.'))
        if not as_root('setup'):
            return False
    reader = Reader(journal=('true',))
    known = reader.enrolled()
    if not known:
        if not finger():
            return False
        if not login_active():
            login(True)
        return True
    good(t('Alles eingerichtet. Angelernte Finger: %d', 'Everything is set up. Added fingers: %d') % len(known))
    on = login_active()
    actions = [(t('Finger anlernen', 'Add a finger'), finger),
               (t('Finger testen', 'Test a finger'), lambda: finger(False)),
               (t('Anmeldung mit dem Finger ausschalten', 'Switch fingerprint login off') if on else
                t('Anmeldung mit dem Finger einschalten', 'Switch fingerprint login on'), lambda: login(not on)),
               (t('Fehler suchen', 'Look for problems'), doctor),
               (t('Leeren Sensor neu messen', 'Measure the empty sensor again'), lambda: as_root('calibrate')),
               (t('Alles entfernen', 'Remove everything'), remove),
               (t('Beenden', 'Quit'), lambda: None)]
    say()
    names = [a[0] for a in actions]
    actions[choose(names, t('Was möchtest du tun?', 'What would you like to do?') + t(' (Enter = 1)', ' (Enter = 1)'))][1]()
    return True


def main(arguments):
    global language
    system = next((v for v in map(os.environ.get, ('LC_ALL', 'LC_MESSAGES', 'LANG')) if v), '')
    language = 'de' if system.startswith('de') else 'en'
    if '--lang' in arguments[:-1]:
        at = arguments.index('--lang')
        language = 'de' if arguments[at + 1] == 'de' else 'en'
        arguments = arguments[:at] + arguments[at + 2:]
    if '--stay' in arguments:  # started from the menu: keep the window open to read the result
        arguments.remove('--stay')
        code = main(arguments + ['--lang', language])
        with contextlib.suppress(EOFError, KeyboardInterrupt):
            input(t('\nEnter schließt das Fenster. ', '\nEnter closes the window. '))
        return code
    actions = {(): guide, ('finger',): finger, ('test',): lambda: finger(False), ('doctor',): doctor, ('remove',): remove,
               ('login', 'on'): lambda: login(True), ('login', 'off'): lambda: login(False), ('setup',): set_up,
               ('calibrate',): calibrate_again if os.geteuid() == 0 else lambda: as_root('calibrate')}
    action = actions.get(tuple(arguments))
    if len(arguments) == 2 and arguments[0] == 'windows':
        path = os.path.abspath(arguments[1])
        action = (lambda: set_up(path)) if os.geteuid() == 0 else lambda: as_root('windows', path)
    if action is None:
        say(__doc__)
        return 0 if arguments in (['--help'], ['-h'], ['help']) else 2
    try:
        return 1 if action() is False else 0
    except Problem as e:
        show(e)
    except KeyboardInterrupt:
        say('\n' + t('Abgebrochen. Weiter geht es jederzeit mit: ', 'Stopped. Go on at any time with: ') + 'fp0081')
    except Exception as e:
        if logging.getLogger().handlers:
            logging.exception('unexpected')
        show(Problem(t('Unerwarteter Fehler: ', 'Unexpected error: ') + '%s: %s' % (type(e).__name__, e), 'fp0081 doctor'))
    return 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
