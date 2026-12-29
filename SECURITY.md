# Security

A fingerprint is convenient, but weaker than a good password. This driver has been tested by one person only.

## What protects you

- The connection to the sensor is encrypted, and the sensor must prove that Synaptics made it. Sensors that are
  plugged in from outside are ignored.
- Pictures of your finger are never stored. Only points for comparing are kept, in `/var/lib/fp0081`, readable
  by root only. Nothing is sent to the internet. The only download is Lenovo's driver, with a fixed SHA-256.
- The service has no network, sees no home folders and passwords, and can write only to its own folder.
- If something is missing or damaged, the service does not start, and you log in with your password.

## Known limits

- How often a stranger's finger is accepted is **not known**. It was not tested with other people's fingers.
- There is no protection against a copied finger.
- The key of the pairing is made from the laptop's model name and serial number. Somebody who knows the serial
  number and can open the laptop could talk to the sensor.
- The sensor does not number its answers, so old ones could be played back while a connection is open. That is
  why it is closed after 5 seconds.
- Anybody who is root on your laptop can read the stored points.

## Reporting a problem

Please do not write the details in a public issue. Open the **Security** tab of this repository and choose
**Report a vulnerability**. If that button is missing, open an issue that only says you found a security
problem, without details.

**Never send files from `/var/lib/fp0081`, recordings, or your laptop's serial number.** A fingerprint cannot be
changed like a password. The output of `fp0081 doctor` is fine.
