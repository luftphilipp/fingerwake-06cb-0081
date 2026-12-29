"""The only part of this project that writes to a sensor: erasing its old pairing and making a new one.

Nothing is written before `examine` has found exactly the kind of sensor that was tested."""
import logging
import time
from binascii import hexlify

import laptop
from validitysensor.device import RebootException, RomInfo, get_factory_bits, identify_sensor
from validitysensor.flash import call_cleanups, get_flash_info, read_tls_flash
from validitysensor.init_flash import init_flash
from validitysensor.blobs import reset_blob
from validitysensor.tls import tls
from validitysensor.usb import usb
from validitysensor.util import assert_status

# Synaptics 57K0 FM-3297-014 with firmware 6.7: (major, minor, build, product) and (major, version).
FIRMWARE = (6, 7, 164, 0x30)
KIND = (0x0190, 0x35)
RESTART = b'\x05\x02\x00'
log = logging.getLogger('fp0081')


class Unsupported(Exception):
    """This is another sensor than the tested one. It was not changed."""


def _connect():
    where = laptop.wait_for_sensor()
    if where is None:
        raise Exception('the sensor has disappeared from the USB bus')
    usb.close()
    tls.reset()
    usb.open(*where)
    return where


def _examine():
    try:
        rom = RomInfo.get()
        firmware = (rom.major, rom.minor, rom.build, rom.product)
        if firmware != FIRMWARE:
            raise Unsupported('firmware %d.%d, build %d, product %#x' % firmware)
        try:
            get_flash_info()
        except Exception as e:
            raise Unsupported(str(e))
        usb.send_init()
        try:
            kind = identify_sensor()
        except Exception as e:
            # A sensor that is paired may keep this to itself. The firmware is the right one.
            log.warning('the sensor does not say its kind: %s', e)
        else:
            if kind != KIND:
                raise Unsupported('sensor kind %#x, version %#x' % kind)
    except Unsupported as e:
        log.error('unsupported: %s', e)
        raise


def examine():
    """Raises Unsupported if this is not the tested kind of sensor. Changes nothing."""
    _connect()
    try:
        _examine()
    finally:
        usb.close()


def pair():
    """Erases the sensor and pairs it with this laptop."""
    if not hasattr(tls, 'psk_encryption_key'):
        raise Exception("cannot read this laptop's serial number")
    where = _connect()
    try:
        _examine()
        # From here on the old pairing is gone. The same steps as in Lenovo's driver.
        assert_status(usb.cmd(reset_blob))
        assert_status(usb.cmd(b'\x10' + bytes(0x61)))
        call_cleanups()
        _restart()
        _format(where)
    finally:
        usb.close()


def _restart():
    try:
        assert_status(usb.cmd(RESTART))
    except Exception as e:  # it may leave the bus while it answers
        log.info('answer to the restart: %r', e)


def _format(where):
    """A few attempts, because the first commands after a restart can fail."""
    problem = None
    for _ in range(5):
        usb.close()
        time.sleep(2)
        laptop.wait_for_sensor(not_address=where)
        try:
            where = _connect()
            if get_flash_info().partitions:
                return
            init_flash()  # ends with a restart
        except RebootException:
            pass
        except Exception as e:
            log.warning('pairing: %r', e)
            problem = e
    raise problem or Exception('the sensor does not keep the pairing')


def factory_values():
    """The 112 calibration values of this very sensor. It must be paired."""
    _connect()
    try:
        get_flash_info()
        usb.send_init()
        tls.parse_tls_flash(read_tls_flash())
        tls.open()
        values = get_factory_bits(0x0e00)[3][4:]
        log.info('factory values: %s', hexlify(values).decode())
        try:
            tls.app(RESTART)
        except Exception as e:
            log.info('answer to the restart: %r', e)
        return values
    finally:
        usb.close()
