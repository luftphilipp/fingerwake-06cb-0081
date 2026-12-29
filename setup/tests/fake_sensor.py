"""A made-up sensor that plays the other side of the pairing. All keys here are invented."""
import hashlib
import hmac
from struct import pack, unpack

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

CURVE = ec.SECP256R1()
FACTORY = bytes(8 + i % 30 for i in range(112))
OK = b'\0\0'


def sha(b):
    return hashlib.sha256(b).digest()


def key(name):
    return ec.derive_private_key(int.from_bytes(sha(name), 'big') >> 1, CURVE)


def prf(secret, seed, length):
    out, a = b'', seed
    while len(out) < length:
        a = hmac.new(secret, a, 'sha256').digest()
        out += hmac.new(secret, a + seed, 'sha256').digest()
    return out[:length]


def aes(k, iv):
    return Cipher(algorithms.AES(k), modes.CBC(iv))


class FakeSensor:
    signer = key(b'signer key')
    own = key(b'sensor key')

    def __init__(self, programs, rom=(1415491824, 164, 6, 7, 1, 0x30), chip=(0xef, 0x40, 4096), kind=(0x35, 0x190),
                 paired=True, fail_at=None):
        self.programs, self.rom, self.chip, self.kind, self.fail_at = programs, rom, chip, kind, fail_at
        self.partitions = 5 if paired else 0
        self.flash = {1: b'\xff' * 0x1000}
        self.commands = []  # without encryption
        self.k = None
        self.restarts = 0

    def cmd(self, b):
        b = bytes(b() if callable(b) else b)
        if b[:4] == b'\x44\0\0\0':
            return self.handshake(b[4:])
        if b[:1] == b'\x17':
            return self.seal(0x17, self.answer(self.unseal(0x17, b[5:])))
        return self.answer(b)

    def writes(self):
        """The commands that change something."""
        return [c for c in self.commands if c[0] in (0x06, 0x08, 0x10, 0x1a, 0x3f, 0x41, 0x4f, 0x05)]

    def answer(self, b):
        self.commands.append(b)
        if self.fail_at is not None and len(self.writes()) == self.fail_at:
            self.fail_at = None
            raise OSError('the cable was pulled out')
        if b[0] == 0x01:
            return OK + pack('<LLBBBB', *self.rom) + bytes(4)
        if b[0] == 0x3e:
            parts = b''.join(pack('<BBHLL', i, 0, 0, 0, 0) for i in range(self.partitions))
            return OK + pack('<HHHHHHH', *self.chip, 0, 256, 0, self.partitions) + parts
        if b == b'\x43\x02':
            return b'\xb0\x04'
        if b[0] == 0x75:
            return OK + pack('<LHH', 0, *self.kind)
        if b[0] == 0x07:
            return OK + pack('<L', 2)
        if b[0] == 0x06:
            assert b in self.programs.values(), 'unknown program'
            if b == self.programs['reset']:
                self.partitions, self.flash = 0, {1: b'\xff' * 0x1000}
            return OK
        if b[0] == 0x4f:
            assert not self.partitions
            self.partitions = 5
            blocks, rest = {}, b[5:]
            while rest:
                n, size = unpack('<HH', rest[:4])
                blocks[n], rest = rest[4:4 + size], rest[4 + size:]
            c = self.certificate = blocks[5]
            self.laptop = ec.EllipticCurvePublicNumbers(
                int.from_bytes(c[8:40], 'little'), int.from_bytes(c[0x4c:0x6c], 'little'), CURVE).public_key()
            return OK + pack('<L', len(c)) + c
        if b[0] == 0x50:
            q = self.own.public_key().public_numbers()
            signed = (pack('<LL', 0x17, 0x20) + q.x.to_bytes(32, 'little') + bytes(0x24)
                      + q.y.to_bytes(32, 'little')).ljust(0x90, b'\0')
            sig = self.signer.sign(signed, ec.ECDSA(hashes.SHA256()))
            blob = (signed + pack('<L', len(sig)) + sig).ljust(400, b'\0')
            return OK + pack('<L', 408) + bytes(4) + blob
        if b[0] == 0x3f:
            self.flash[b[1]] = b'\xff' * 0x1000
            return OK
        if b[0] == 0x41:
            self.flash[b[1]] = b[13:]
            return OK
        if b[0] == 0x40:
            data = self.flash[b[1]]
            return OK + pack('<LH', len(data), 0) + data
        if b[0] == 0x6f:
            value = bytes(4) + FACTORY
            return OK + pack('<LL', 0, 1) + pack('<LHHHH', 0, len(value), 0xe00, 3, 0) + value
        if b[0] == 0x05:
            self.restarts += 1
            self.k = None
            return OK
        assert b[0] in (0x08, 0x10, 0x19, 0x1a), 'unknown command %s' % b[:8].hex()
        return OK

    # --- the encrypted connection ---

    def record(self, kind, b):
        return pack('>BBBH', kind, 3, 3, len(b)) + b

    def seal(self, kind, b):
        k = self.old_k if self.k is None else self.k
        b += hmac.new(k[1], pack('>BBBH', kind, 3, 3, len(b)) + b, 'sha256').digest()
        n = 16 - len(b) % 16
        e = aes(k[3], bytes(16)).encryptor()
        return self.record(kind, bytes(16) + e.update(b + bytes([n - 1]) * n) + e.finalize())

    def unseal(self, kind, b):
        d = aes(self.k[2], b[:16]).decryptor()
        m = d.update(b[16:]) + d.finalize()
        m = m[:-1 - m[-1]]
        m, mac = m[:-32], m[-32:]
        assert mac == hmac.new(self.k[0], pack('>BBBH', kind, 3, 3, len(m)) + m, 'sha256').digest()
        self.old_k = self.k
        return m

    def handshake(self, b):
        records = []
        while b:
            n = int.from_bytes(b[3:5], 'big')
            records.append(b[5:5 + n])
            b = b[5 + n:]
        if len(records) == 1:
            self.client, self.server = records[0][6:38], sha(b'server')
            body = b'\3\3' + self.server + b'\7' + bytes(7) + b'\xc0\5\0'
            r = b'\2\0\0' + bytes([len(body)]) + body + bytes.fromhex('0d00000401400000 0e000000')
            self.seen = records[0] + r
            return self.record(0x16, r)
        messages, _, finished = records
        parts, rest = [], messages
        while rest:
            n = 4 + int.from_bytes(rest[1:4], 'big')
            parts.append(rest[:n])
            rest = rest[n:]
        certificate, exchange, verify = parts
        self.laptop.verify(verify[4:], self.seen + certificate + exchange, ec.ECDSA(hashes.SHA256()))
        self.seen += messages
        shared = self.own.exchange(ec.ECDH(), ec.EllipticCurvePublicKey.from_encoded_point(CURVE, exchange[4:]))
        master = prf(shared, b'master secret' + self.client + self.server, 48)
        k = prf(master, b'key expansion' + self.client + self.server, 128)
        self.k = self.old_k = [k[i:i + 32] for i in range(0, 128, 32)]
        h = sha(self.seen)
        assert self.unseal(0x16, finished) == b'\x14\0\0\x0c' + prf(master, b'client finished' + h, 12)
        proof = b'\x14\0\0\x0c' + prf(master, b'server finished' + h, 12)
        return self.record(0x14, b'\1') + self.seal(0x16, proof)


def trust(tls_module):
    """Lets the driver accept our signer in place of Synaptics."""
    import types
    real = tls_module.ec
    s = FakeSensor.signer.public_key().public_numbers()
    fake = types.SimpleNamespace(**{n: getattr(real, n) for n in dir(real) if not n.startswith(('__', 'SECT'))})
    fake.EllipticCurvePublicNumbers = lambda x, y, c: real.EllipticCurvePublicNumbers(
        *((s.x, s.y) if x >> 240 == 0xf727 else (x, y)), c)
    tls_module.ec = fake
