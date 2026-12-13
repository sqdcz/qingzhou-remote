import datetime
import hashlib
import os
import ssl
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.backends import default_backend
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, padding, rsa
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.x509.oid import NameOID


class PairingFixture:
    def __init__(self, directory: Path):
        self.key = rsa.generate_private_key(public_exponent=65537, key_size=2048, backend=default_backend())
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, 'Qingzhou Windows helper fixture')])
        now = datetime.datetime.utcnow()
        self.cert = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(self.key.public_key())
                     .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(days=1))
                     .not_valid_after(now + datetime.timedelta(days=1)).sign(self.key, hashes.SHA256(), default_backend()))
        self.pem = self.cert.public_bytes(serialization.Encoding.PEM)
        (directory / 'cert.pem').write_bytes(self.pem)
        (directory / 'key.pem').write_bytes(self.key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.TraditionalOpenSSL, serialization.NoEncryption()))
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.tls.load_cert_chain(str(directory / 'cert.pem'), str(directory / 'key.pem'))
        self.pin = None
        self.paired = False

    def aes(self, value, decrypt=False):
        cipher = Cipher(algorithms.AES(self.aes_key), modes.ECB(), default_backend())
        operation = cipher.decryptor() if decrypt else cipher.encryptor()
        return operation.update(value) + operation.finalize()

    def handle(self, params, is_tls):
        if params.get('phrase') == ['getservercert']:
            assert not is_tls and self.pin is not None
            self.client = x509.load_pem_x509_certificate(bytes.fromhex(params['clientcert'][0]), default_backend())
            self.aes_key = hashlib.sha256(bytes.fromhex(params['salt'][0]) + self.pin.encode('ascii')).digest()[:16]
            self.secret = os.urandom(16)
            self.challenge = os.urandom(16)
            return '<paired>1</paired><plaincert>' + self.pem.hex() + '</plaincert>'
        if 'clientchallenge' in params:
            assert not is_tls
            challenge = self.aes(bytes.fromhex(params['clientchallenge'][0]), decrypt=True)
            proof = hashlib.sha256(challenge + self.cert.signature + self.secret).digest()
            return '<paired>1</paired><challengeresponse>' + self.aes(proof + self.challenge).hex() + '</challengeresponse>'
        if 'serverchallengeresp' in params:
            assert not is_tls
            self.client_proof = self.aes(bytes.fromhex(params['serverchallengeresp'][0]), decrypt=True)
            proof = self.secret + self.key.sign(self.secret, padding.PKCS1v15(), hashes.SHA256())
            return '<paired>1</paired><pairingsecret>' + proof.hex() + '</pairingsecret>'
        if 'clientpairingsecret' in params:
            assert not is_tls
            proof = bytes.fromhex(params['clientpairingsecret'][0])
            secret, signature = proof[:16], proof[16:]
            public = self.client.public_key()
            if isinstance(public, rsa.RSAPublicKey):
                public.verify(signature, secret, padding.PKCS1v15(), hashes.SHA256())
            else:
                assert isinstance(public, ec.EllipticCurvePublicKey)
                public.verify(signature, secret, ec.ECDSA(hashes.SHA256()))
            assert self.client_proof == hashlib.sha256(self.challenge + self.client.signature + secret).digest()
            self.client_verified = True
            return '<paired>1</paired>'
        assert is_tls and params.get('phrase') == ['pairchallenge'] and self.client_verified
        self.paired = True
        return '<paired>1</paired>'
