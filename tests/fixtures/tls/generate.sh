#!/bin/bash
# Regenerates the TLS fixtures for `cargo xtask browser`. Needs OpenSSL 3.4+.
# Nothing here is a real certificate: the test CA is trusted only by the test
# image (xtask copies ca.der into /etc/ssl/certs there), and its private key is
# deleted after signing. The certificates are valid for 100 years so the test
# does not decay; `expired` ended in 2020 on purpose.
set -e
export MSYS_NO_PATHCONV=1
cd "$(dirname "$0")"
rm -f *.pem *.der *.key *.srl *.csr *.cnf
mkca() { # name
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout "$1.cakey" -out "$1.pem" -days 36500 \
    -subj "/CN=Stoat Test $1" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
}
leaf() { # name ca subjectAltName [extra openssl x509 args]
  name=$1; ca=$2; san=$3; shift 3
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout "$name.key" -out "$name.csr" -subj "/CN=stoat.test" 2>/dev/null
  printf "subjectAltName=%s\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n" "$san" > "$name.cnf"
  openssl x509 -req -in "$name.csr" -CA "$ca.pem" -CAkey "$ca.cakey" -CAcreateserial -out "$name.pem" -extfile "$name.cnf" "$@" 2>/dev/null
  openssl pkcs8 -topk8 -nocrypt -in "$name.key" -out "$name.key.p8" && mv "$name.key.p8" "$name.key"
}
mkca ca
mkca futureca
mkca rogue
leaf good ca "DNS:stoat.test,IP:10.0.2.2,IP:127.0.0.1" -days 36500
leaf wrongname ca "DNS:other.test" -days 36500
leaf expired ca "IP:10.0.2.2,IP:127.0.0.1" -not_before 20190101000000Z -not_after 20200101000000Z
leaf future futureca "DNS:stoat.test,IP:10.0.2.2,IP:127.0.0.1" -not_before 20300101000000Z -not_after 20310101000000Z
leaf untrusted rogue "IP:10.0.2.2,IP:127.0.0.1" -days 36500
openssl x509 -in ca.pem -outform der -out ca.der
openssl x509 -in futureca.pem -outform der -out futureca.der
rm -f *.cakey *.srl *.csr *.cnf rogue.pem futureca.pem
ls
