#!/usr/bin/env python3
"""Records a session between the Python driver and a made-up sensor.

All keys, names and answers here are invented; nothing comes from a real sensor or laptop.
The random numbers are fixed, so the Rust version must send exactly the same bytes.
Run from fp0081d/:  python3 tests/make_session_vectors.py > tests/data/session.txt
"""
import hashlib
import hmac
import os
import sys
import types
from struct import pack

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, '../../setup'))

from cryptography.hazmat.primitives import hashes  # noqa: E402
from cryptography.hazmat.primitives.asymmetric import ec  # noqa: E402
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes  # noqa: E402
from validitysensor import init_flash, tls as T  # noqa: E402

CURVE = ec.SECP256R1()
sha = lambda b: hashlib.sha256(b).digest()  # noqa: E731
key = lambda name: ec.derive_private_key(int.from_bytes(sha(name), 'big') >> 1, CURVE)  # noqa: E731
numbers = lambda k: k.public_key().public_numbers()  # noqa: E731
SIGN = ec.ECDSA(hashes.SHA256(), deterministic_signing=True)


class Stream:
    """Fixed "random" bytes; remembers how many were used."""

    def __init__(self, name):
        self.name, self.used = name, b''

    def __call__(self, n):
        out = b''.join(sha(self.name + pack('<LL', len(self.used), i)) for i in range(n // 32 + 1))[:n]
        self.used += out
        return out


stream, sensor_stream = Stream(b'laptop'), Stream(b'sensor')

# --- make the Python driver repeatable (its files stay unchanged) ---
fake_ec = types.SimpleNamespace(**{n: getattr(ec, n) for n in dir(ec) if not n.startswith('__')})
fake_ec.generate_private_key = lambda c, b=None: ec.derive_private_key(int.from_bytes(stream(32), 'big'), c)
fake_ec.ECDSA = lambda a: ec.ECDSA(a, deterministic_signing=True)
T.ec = fake_ec
T.os = types.SimpleNamespace(urandom=stream)
init_flash.ec, init_flash.os = fake_ec, types.SimpleNamespace(urandom=Stream(b'pairing'))

# --- made-up laptop, sensor and signer ---
NAME, SERIAL = 'Made-up Laptop', 'TEST1234'
laptop, sensor, signer = key(b'laptop key'), key(b'sensor key'), key(b'signer key')


class FakeUsb:
    """Plays the sensor. Checks everything the driver sends."""

    def __init__(self):
        self.log = []

    def cmd(self, b):
        b = bytes(b)
        r = self.handshake(b[4:]) if b[:4] == b'\x44\0\0\0' else self.app(b)
        self.log.append((b, r))
        return r

    def record(self, t, b):
        return pack('>BBBH', t, 3, 3, len(b)) + b

    def seal(self, t, b):
        b += hmac.new(self.k[1], pack('>BBBH', t, 3, 3, len(b)) + b, 'sha256').digest()
        n = 16 - len(b) % 16
        b += bytes([n - 1]) * n
        iv = sensor_stream(16)
        e = Cipher(algorithms.AES(self.k[3]), modes.CBC(iv)).encryptor()
        return self.record(t, iv + e.update(b) + e.finalize())

    def unseal(self, t, b):
        d = Cipher(algorithms.AES(self.k[2]), modes.CBC(b[:16])).decryptor()
        m = d.update(b[16:]) + d.finalize()
        m = m[:-1 - m[-1]]
        m, mac = m[:-32], m[-32:]
        assert mac == hmac.new(self.k[0], pack('>BBBH', t, 3, 3, len(m)) + m, 'sha256').digest()
        return m

    def handshake(self, b):
        recs = []
        while b:
            n = int.from_bytes(b[3:5], 'big')
            recs.append((b[0], b[5:5 + n]))
            b = b[5 + n:]
        if len(recs) == 1:
            hello = recs[0][1]
            self.crnd, self.srnd = hello[6:38], sensor_stream(32)
            body = b'\3\3' + self.srnd + b'\7' + b'\1\2\3\4\5\6\7' + b'\xc0\5\0'
            r = b'\2\0\0' + bytes([len(body)]) + body + bytes.fromhex('0d0000040140 0000 0e000000')
            self.seen = hello + r
            return self.record(0x16, r)
        (_, msgs), (cc, one), (_, fin) = recs
        assert (cc, one) == (0x14, b'\1')
        parts, rest = [], msgs
        while rest:
            n = 4 + int.from_bytes(rest[1:4], 'big')
            parts.append(rest[:n])
            rest = rest[n:]
        cert, kex, verify = parts
        q = ec.EllipticCurvePublicKey.from_encoded_point(CURVE, kex[4:])
        laptop.public_key().verify(verify[4:], self.seen + cert + kex, ec.ECDSA(hashes.SHA256()))
        self.seen += msgs
        self.master = T.prf(sensor.exchange(ec.ECDH(), q), b'master secret' + self.crnd + self.srnd, 48)
        k = T.prf(self.master, b'key expansion' + self.crnd + self.srnd, 128)
        self.k = [k[i:i + 32] for i in range(0, 128, 32)]
        h = sha(self.seen)
        assert self.unseal(0x16, fin) == b'\x14\0\0\x0c' + T.prf(self.master, b'client finished' + h, 12)
        proof = b'\x14\0\0\x0c' + T.prf(self.master, b'server finished' + h, 12)
        return self.record(0x14, b'\1') + self.seal(0x16, proof)

    def app(self, b):
        self.unseal(0x17, b[5:])
        # every padding length, and one answer as big as a real image block
        n = len(self.log)
        return self.seal(0x17, b'\0\0' + sha(b'answer')[:n] if n < 18 else bytes(i % 251 for i in range(4806)))


usb = FakeUsb()
t = T.Tls(usb)
t.set_hwkey(NAME, SERIAL)
p = numbers(laptop)
T.tls.set_hwkey(NAME, SERIAL)
priv = init_flash.encrypt_key(laptop.private_numbers().private_value, p)
q = numbers(sensor)
le = lambda n: n.to_bytes(32, 'little')  # noqa: E731
signed = (pack('<LL', 0x17, 0x20) + le(q.x) + bytes(0x24) + le(q.y)).ljust(0x90, b'\0')
sig = signer.sign(signed, SIGN)
t.priv_blob, t.tls_cert = priv, init_flash.make_cert(p)[:184]
t.ecdh_blob = (signed + pack('<L', len(sig)) + sig).ljust(400, b'\0')
partition = t.make_tls_flash()

# The driver reads its own pairing data back, except that our signer replaces Synaptics.
s = numbers(signer)
real = fake_ec.EllipticCurvePublicNumbers
fake_ec.EllipticCurvePublicNumbers = lambda x, y, c: real(s.x, s.y, c) if x >> 240 == 0xf727 else real(x, y, c)
t.parse_tls_flash(partition)

stream.used = b''
t.open()
answers = []
for i in range(17):
    answers.append((b'\x01' if i % 2 else b'\x3e', t.app(b'\x01' if i % 2 else b'\x3e')))
assert len(answers[-1][1]) == 4806, len(answers[-1][1])

print('# Made by tests/make_session_vectors.py. Everything here is invented.')
print('name', NAME.encode().hex())
print('serial', SERIAL.encode().hex())
print('signer', (b'\4' + s.x.to_bytes(32, 'big') + s.y.to_bytes(32, 'big')).hex())
print('partition', partition.hex())
print('random', stream.used.hex())
for out, back in usb.log:
    print('send', out.hex())
    print('reply', back.hex())
for c, a in answers:
    print('command', c.hex())
    print('answer', a.hex())
