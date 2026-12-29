import logging
import typing
from binascii import hexlify

import usb.core as ucore

from .blobs import init_hardcoded
from .util import assert_status


class Usb:
    def __init__(self):
        self.trace_enabled = False
        self.dev: typing.Optional[ucore.Device] = None

    def open(self, bus: int, address: int):
        dev = ucore.find(custom_match=lambda d: (d.bus, d.address, d.idVendor, d.idProduct) ==
                         (bus, address, 0x06cb, 0x0081))
        if dev is None:
            raise Exception('The sensor is not on the USB bus')
        self.dev = dev
        self.dev.default_timeout = 15000
        # set_configuration() on an already configured 0081 makes it drop/garble the
        # reply to the next command, so only configure it when it is unconfigured.
        try:
            dev.get_active_configuration()
        except ucore.USBError:
            dev.set_configuration()

    def close(self):
        if self.dev is not None:
            try:
                import usb.util
                usb.util.dispose_resources(self.dev)
            except Exception:
                pass
        self.dev = None

    def send_init(self):
        assert_status(self.cmd(b'\x01'))  # RomInfo.get()
        assert_status(self.cmd(b'\x19'))
        self.cmd(b'\x43\x02')  # firmware extension; this sensor has none
        assert_status(self.cmd(init_hardcoded))

    def cmd(self, out: typing.Union[bytes, typing.Callable[[], bytes]]):
        out = out() if callable(out) else out
        self.trace('>cmd> %s' % hexlify(out).decode())
        self.dev.write(1, out)
        resp = bytes(self.dev.read(129, 100 * 1024))
        self.trace('<cmd< %s' % hexlify(resp).decode())
        return resp

    def trace(self, s: str):
        if self.trace_enabled:
            logging.debug(s)


usb = Usb()
