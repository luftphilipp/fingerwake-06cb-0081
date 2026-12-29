import typing
from struct import pack, unpack

from .blobs import db_write_enable
from .tls import tls
from .util import assert_status, unhex


class FlashIcInfo:
    def __init__(self, name: str, jid0: int, jid1: int, size: int, secror_size: int, sector_erase_cmd: int):
        self.name, self.jid0, self.jid1, self.size = name, jid0, jid1, size
        self.secror_size, self.sector_erase_cmd = secror_size, sector_erase_cmd


# Only chips with 1 MiB: the partition table for this sensor needs all of it.
flash_ic_table = [
    FlashIcInfo('M25P80', 0x20, 0x20, 1048576, 0x10000, 0xd8),
    FlashIcInfo('W25X80A', 0xef, 0x30, 1048576, 0x1000, 0x20),
    FlashIcInfo('W25Q80B', 0xef, 0x40, 1048576, 0x1000, 0x20),
    FlashIcInfo('MX25V8035F', 0xc2, 0x23, 1048576, 0x1000, 0x20),
    FlashIcInfo('AT25SF081', 0x1f, 0x85, 1048576, 0x1000, 0x20),
    FlashIcInfo('GD25Q80C', 0xc8, 0x40, 1048576, 0x1000, 0x20),
]


def flash_ic_table_lookup(jedec_id0: int, jedec_id1: int, size: int):
    for i in flash_ic_table:
        if (i.jid0, i.jid1, i.size) == (jedec_id0, jedec_id1, size):
            return i


# type 01 is for the firmware - written blocks are decrypted on the fly using fw key
# access lvl:
# 2 -- write only
# 7 -- can read/write even without TLS
class PartitionInfo:
    def __init__(self, id: int, type: int, access_lvl: int, offset: int, size: int):
        self.id, self.type, self.access_lvl, self.offset, self.size = id, type, access_lvl, offset, size

    def __repr__(self):
        return 'PartitionInfo(0x%02x, 0x%02x, 0x%04x, 0x%08x, 0x%08x)' % (
            self.id, self.type, self.access_lvl, self.offset, self.size)


class FlashInfo:
    def __init__(self, ic: FlashIcInfo, blocks: int, unknown0: int, blocksize: int, unknown1: int,
                 partitions: typing.Sequence[PartitionInfo]):
        self.ic = ic
        self.blocks = blocks
        self.unknown0 = unknown0
        self.blocksize = blocksize
        self.unknown1 = unknown1
        self.partitions = partitions

    def __repr__(self):
        return 'FlashInfo(%s, 0x%x, 0x%x, 0x%x, 0x%x, %s)' % (repr(
            self.ic), self.blocks, self.unknown0, self.blocksize, self.unknown1,
                                                              repr(self.partitions))


def get_flash_info():
    rsp = tls.cmd(unhex('3e'))
    assert_status(rsp)
    rsp = rsp[2:]
    hdr = rsp[:0xe]
    rsp = rsp[0xe:]
    jid0, jid1, blocks, unknown0, blocksize, unknown1, pcnt = unpack('<HHHHHHH', hdr)

    ic = flash_ic_table_lookup(jid0, jid1, blocks * blocksize)

    if ic is None:
        raise Exception('Unknown flash IC. JEDEC id=%x:%x, size=%dx%d' %
                        (jid0, jid1, blocks, blocksize))

    partitions = [rsp[i * 0xc:(i + 1) * 0xc] for i in range(0, pcnt)]
    partitions = [unpack('<BBHLL', i) for i in partitions]
    partitions = [PartitionInfo(*i) for i in partitions]

    return FlashInfo(ic, blocks, unknown0, blocksize, unknown1, partitions)


def call_cleanups():
    rsp = tls.cmd(b'\x1a')
    err = unpack('<H', rsp[:2])[0]
    if err == 0x0491:  # Nothing to commit
        return  # don't throw an exception, just ignore
    assert_status(rsp)


def erase_flash(partition: int):
    assert_status(tls.cmd(db_write_enable))
    try:
        assert_status(tls.cmd(pack('<BB', 0x3f, partition)))
    finally:
        call_cleanups()


def read_flash(partition: int, addr: int, size: int) -> bytes:
    cmd = pack('<BBBHLL', 0x40, partition, 1, 0, addr, size)
    rsp = tls.cmd(cmd)
    assert_status(rsp)
    sz, = unpack('<xxLxx', rsp[:8])

    return rsp[8:8 + sz]


def write_flash(partition: int, addr: int, buf: bytes):
    tls.cmd(db_write_enable)
    cmd = pack('<BBBHLL', 0x41, partition, 1, 0, addr, len(buf)) + buf
    try:
        rsp = tls.cmd(cmd)
        assert_status(rsp)
    finally:
        call_cleanups()


def read_tls_flash():
    return read_flash(1, 0, 0x1000)
