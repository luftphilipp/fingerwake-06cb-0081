"""Questions to the sensor, from sensor.py of python-validity."""
from struct import pack, unpack

from .tls import tls
from .util import assert_status


class RebootException(Exception):
    pass


class RomInfo:
    @classmethod
    def get(cls):
        rsp = tls.cmd(b'\x01')
        assert_status(rsp)
        return cls(*unpack('<LLBBxB', rsp[2:14]))

    def __init__(self, timestamp: int, build: int, major: int, minor: int, product: int):
        self.timestamp, self.build, self.major, self.minor, self.product = timestamp, build, major, minor, product


def read_hw_reg32(addr: int):
    rsp = tls.cmd(pack('<BLB', 7, addr, 4))
    assert_status(rsp)
    rsp, = unpack('<L', rsp[2:])
    return rsp


def write_hw_reg32(addr: int, val: int):
    rsp = tls.cmd(pack('<BLLB', 8, addr, val, 4))
    assert_status(rsp)


def identify_sensor():
    """The kind of sensor: (major, version)."""
    rsp = tls.cmd(b'\x75')
    assert_status(rsp)
    zeroes, version, major = unpack('<LHH', rsp[2:])
    if zeroes != 0:
        raise Exception('This was not expected')
    return major, version


def get_factory_bits(tag: int):
    """Calibration values that were stored when the sensor was made."""
    rsp = tls.cmd(pack('<B H HL', 0x6f, tag, 0, 0))
    assert_status(rsp)
    _, entries = unpack('<LL', rsp[2:10])
    rsp = rsp[10:]
    rc = {}
    for _ in range(entries):
        _, length, _, subtag, _ = unpack('<LHHHH', rsp[:12])
        value, rsp = rsp[12:12 + length], rsp[12 + length:]
        if len(value) != length:
            raise Exception('Truncated response %d != %d' % (len(value), length))
        rc[subtag] = value
    if rsp:
        raise Exception('Garbage at the end of reply')
    return rc
