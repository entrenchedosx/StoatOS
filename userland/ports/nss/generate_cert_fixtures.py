#!/usr/bin/env python3
"""Generate the X.509 fixtures used by certverify_test.c.

The resulting cert_fixtures.h is committed so the guest test is reproducible
without a host certificate toolchain. Regenerate with:
    python generate_cert_fixtures.py cert_fixtures.h

All certificates use RSA-2048 with SHA-256 signatures. Times are fixed so the
positive chain is valid across the project's test window and the negative
certificates are unambiguously expired or not yet valid.
"""
import datetime
import sys
import textwrap

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID


def key():
    return rsa.generate_private_key(public_exponent=65537, key_size=2048)


def name(cn):
    return x509.Name([
        x509.NameAttribute(NameOID.COUNTRY_NAME, "US"),
        x509.NameAttribute(NameOID.ORGANIZATION_NAME, "StoatOS"),
        x509.NameAttribute(NameOID.COMMON_NAME, cn),
    ])


def issue(subject_key, subject, issuer_key, issuer, serial, not_before, not_after,
          *, ca=False, path_length=None, san=None):
    builder = (
        x509.CertificateBuilder()
        .subject_name(subject)
        .issuer_name(issuer)
        .public_key(subject_key.public_key())
        .serial_number(serial)
        .not_valid_before(not_before)
        .not_valid_after(not_after)
        .add_extension(x509.BasicConstraints(ca=ca, path_length=path_length), critical=True)
        .add_extension(
            x509.KeyUsage(
                digital_signature=True,
                content_commitment=False,
                key_encipherment=not ca,
                data_encipherment=False,
                key_agreement=False,
                key_cert_sign=ca,
                crl_sign=ca,
                encipher_only=False,
                decipher_only=False,
            ),
            critical=True,
        )
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(subject_key.public_key()), critical=False)
        .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(issuer_key.public_key()), critical=False)
    )
    if san:
        builder = builder.add_extension(x509.SubjectAlternativeName([x509.DNSName(san)]), critical=False)
    if not ca:
        builder = builder.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
    return builder.sign(issuer_key, hashes.SHA256())


def der(cert):
    return cert.public_bytes(serialization.Encoding.DER)


def emit(out, symbol, data):
    out.write(f"static const unsigned char {symbol}[] = {{\n")
    for line in textwrap.wrap(", ".join(f"0x{byte:02x}" for byte in data), 96):
        out.write(f"    {line}\n")
    out.write("};\n")
    out.write(f"static const unsigned int {symbol}_len = {len(data)}u;\n\n")


def main(path):
    root_key, intermediate_key = key(), key()
    leaf_key, expired_key, future_key = key(), key(), key()
    untrusted_root_key, untrusted_leaf_key = key(), key()

    root_name = name("StoatOS Test Root CA")
    intermediate_name = name("StoatOS Test Intermediate CA")
    untrusted_root_name = name("StoatOS Untrusted Root CA")
    utc = datetime.timezone.utc
    long_start = datetime.datetime(2020, 1, 1, tzinfo=utc)
    long_end = datetime.datetime(2035, 1, 1, tzinfo=utc)

    root = issue(root_key, root_name, root_key, root_name, 0x1001, long_start, long_end,
                 ca=True, path_length=1)
    intermediate = issue(intermediate_key, intermediate_name, root_key, root_name, 0x1002,
                         long_start, long_end, ca=True, path_length=0)
    leaf = issue(leaf_key, name("localhost"), intermediate_key, intermediate_name, 0x2001,
                 datetime.datetime(2024, 1, 1, tzinfo=utc), long_end, san="localhost")
    expired = issue(expired_key, name("expired.localhost"), intermediate_key, intermediate_name, 0x2002,
                    datetime.datetime(2010, 1, 1, tzinfo=utc), datetime.datetime(2011, 1, 1, tzinfo=utc),
                    san="expired.localhost")
    future = issue(future_key, name("future.localhost"), intermediate_key, intermediate_name, 0x2003,
                   datetime.datetime(2035, 6, 1, tzinfo=utc), datetime.datetime(2036, 1, 1, tzinfo=utc),
                   san="future.localhost")
    untrusted_root = issue(untrusted_root_key, untrusted_root_name, untrusted_root_key, untrusted_root_name,
                           0x3001, long_start, long_end, ca=True, path_length=1)
    untrusted_leaf = issue(untrusted_leaf_key, name("untrusted.localhost"), untrusted_root_key,
                           untrusted_root_name, 0x3002, long_start, long_end, san="untrusted.localhost")

    # The tampered fixture must have its own issuer/serial identity. Reusing
    # the valid leaf's serial makes NSS reject it as a conflicting duplicate
    # during import, before signature verification can run.
    tampered_leaf = issue(leaf_key, name("tampered.localhost"), intermediate_key, intermediate_name, 0x2004,
                          datetime.datetime(2024, 1, 1, tzinfo=utc), long_end, san="tampered.localhost")
    tampered_der = bytearray(der(tampered_leaf))
    tampered_der[-1] ^= 0x01
    tampered = bytes(tampered_der)

    with open(path, "w", encoding="ascii") as out:
        out.write("/* Generated by generate_cert_fixtures.py; do not edit by hand. */\n")
        out.write("#ifndef STOATOS_CERT_FIXTURES_H\n#define STOATOS_CERT_FIXTURES_H\n\n")
        emit(out, "cert_root_der", der(root))
        emit(out, "cert_intermediate_der", der(intermediate))
        emit(out, "cert_leaf_der", der(leaf))
        emit(out, "cert_expired_der", der(expired))
        emit(out, "cert_future_der", der(future))
        emit(out, "cert_untrusted_root_der", der(untrusted_root))
        emit(out, "cert_untrusted_leaf_der", der(untrusted_leaf))
        emit(out, "cert_tampered_leaf_der", tampered)
        out.write("#endif\n")
    print(f"wrote {path}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "cert_fixtures.h")
