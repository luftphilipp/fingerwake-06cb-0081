<p align="center"><img src="docs/images/banner-de.svg" alt="Fingerwake: der Fingerabdruck-Sensor 06cb:0081 unter Linux" width="760"></p>

# Fingerwake (06cb:0081): Synaptics-Fingerabdruck-Treiber für Linux

<p align="center"><a href="README.md">English</a> · <b>Deutsch</b></p>

Dein Laptop hat einen Fingerabdruck-Leser, aber Linux ignoriert ihn? Wenn es der Synaptics **06cb:0081** ist,
weckt ihn dieses Projekt auf: für `sudo`, Sperrbildschirm und Anmeldung. Ein Befehl führt dich durch alles.

Gemacht für Debian, Ubuntu und Linux Mint. Der Sensor steckt zum Beispiel im Lenovo Yoga 720-15IKB und im
IdeaPad 520-15IKB.

Hast du diesen Sensor? Dann zeigt dieser Befehl eine Zeile: `lsusb -d 06cb:0081`

## Auf einen Blick

| | |
|---|---|
| USB-ID | `06cb:0081` (Hersteller Synaptics; in Windows `VID_06CB&PID_0081`) |
| Bekannte Laptops | Lenovo Yoga 720-15IKB (80X7), Lenovo IdeaPad 520-15IKB |
| Systeme | Debian, Ubuntu, Linux Mint, mit fprintd und systemd |
| Typische Anzeichen | `fprintd-enroll` meldet „No devices available“; kein Fingerabdruck in den Einstellungen |

## Installieren

```
git clone https://github.com/luftphilipp/fingerwake-06cb-0081
cd fingerwake-06cb-0081
./install.sh
```

Das ist alles. Zuerst wird dein Laptop geprüft, dann das Programm gebaut. Danach führt es dich durch die
Einrichtung und sagt, wann du den Finger auflegen und abheben sollst. Später startest du es jederzeit mit
**`fp0081`** oder aus dem Startmenü.

<p align="center"><img src="docs/images/setup-de.svg" alt="Die Einrichtung im Terminal" width="760"></p>

<details><summary>So wird ein Finger angelernt und getestet</summary>

<p align="center"><img src="docs/images/enroll-de.svg" alt="Finger anlernen" width="760"></p>

<p align="center"><img src="docs/images/test-de.svg" alt="Finger testen" width="760"></p>

</details>

## Wenn etwas nicht geht

| Problem | Was hilft |
|---|---|
| Irgendetwas | `fp0081 doctor` findet den Fehler und sagt, was zu tun ist |
| Dein Finger wird oft nicht erkannt | `fp0081 finger` und neu anlernen |
| Reagiert ohne Finger oder gar nicht | `fp0081 calibrate` |
| Der Download von Lenovo klappt nicht | `fp0081 windows DATEI` mit Lenovos Treiber-Datei oder dem Ordner deiner Windows-Festplatte |
| Geht nicht mehr, nachdem du Windows benutzt hast | `fp0081` und neu koppeln |
| Du willst es loswerden | `fp0081 remove` |

Dein Passwort funktioniert immer weiter.

<p align="center"><img src="docs/images/doctor-de.svg" alt="fp0081 doctor sucht Fehler" width="760"></p>

## Kann das meinen Laptop kaputt machen?

Es ist so gebaut, dass es andere Laptops in Ruhe lässt:

<p align="center"><img src="docs/images/safety-de.svg" alt="Fünf Prüfungen vor dem Koppeln" width="760"></p>

- Ohne eingebauten 06cb:0081 hört es auf und ändert nichts.
- Bevor es in den Sensor schreibt, prüft es Firmware, Sensortyp und Speicherchip. Ist etwas anders als
  getestet, hört es auf.
- Das Koppeln **löscht, was im Sensor gespeichert ist**. Die Anmeldung per Finger in Windows musst du danach
  neu einrichten. Es passiert nur nach deinem Ja, nicht mit fast leerem Akku, und Strg+C unterbricht es nicht.
- Schlägt ein Schritt fehl, werden die Änderungen am System zurückgenommen. Koppeln lässt sich wiederholen.
- Wird im Test ein fremder Finger angenommen, löscht es den Abdruck wieder.

## Geht das auch mit anderen Fingerabdruck-Sensoren?

Nein, nur mit **06cb:0081**. Jeder Sensortyp spricht seine eigene Sprache und braucht eigene Programme. Darum
lehnt dieses Werkzeug alle anderen absichtlich ab. Welchen du hast, zeigt `lsusb`. Dann schau hier:

- [Sensoren, die Linux schon kann](https://fprint.freedesktop.org/supported-devices.html): einfach die Einstellungen deines Desktops benutzen.
- `138a:0090`, `138a:0097`, `138a:009d`, `06cb:009a`: siehe [python-validity](https://github.com/uunicorn/python-validity).

## So funktioniert es

<p align="center"><img src="docs/images/how-de.svg" alt="Vom Finger bis zum offenen Bildschirm" width="760"></p>

## Wie gut ist es getestet?

**Experimentell.** Getestet von einer Person an einem Tag auf einem Lenovo Yoga 720-15IKB mit Linux Mint 27:

| Version 2.0 mit echtem Sensor | Ergebnis |
|---|---|
| Angelernter Finger erkannt | 4 von 4, 35 bis 90 Punkte (nötig: 15) |
| Andere Finger derselben Person abgelehnt | 4 von 4, höchstens 5 Punkte |
| `sudo` und Sperrbildschirm von Linux Mint | funktionieren |

Noch nicht getestet: Finger anderer Leute, `install.sh` als Ganzes und andere Debian- und Ubuntu-Versionen. Lies
[SECURITY.md](SECURITY.md), bevor du dich damit anmeldest.

Lizenz: MIT. Dieses Projekt hat nichts mit Synaptics oder Lenovo zu tun.
