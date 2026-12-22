#!/bin/sh
# Makes the .msi files of the tests of `rel::same` (CC0-1.0): a small program that does nothing, unsigned and
# signed with a throw-away certificate, each packaged, and the second package signed as well. Run it by hand
# (msitools, osslsigncode, openssl, python3); the files have times and a new key in them, so no check makes
# them again.
#
#   before.msi  the approved package       after.msi   made again from the signed program
#   signed.msi  after.msi, signed          other.msi   made from a program with one other byte
set -eu
out=$(cd "$(dirname "$0")" && pwd) work=$(mktemp -d)
cd "$work"
python3 - <<'P'
import struct
b = bytearray(0x400)
def put(at, form, *v): struct.pack_into("<" + form, b, at, *v)
b[0:2] = b"MZ"; put(0x3C, "I", 0x80); b[0x80:0x84] = b"PE\0\0"
put(0x84, "HHIIIHH", 0x8664, 1, 0, 0, 0, 240, 0x22)
put(0x98, "HBBIIIII", 0x20B, 1, 0, 0x200, 0, 0, 0x1000, 0x1000)
put(0xB0, "QIIHHHHHHIIIIHH", 0x140000000, 0x1000, 0x200, 6, 0, 0, 0, 6, 0, 0, 0x2000, 0x200, 0, 3, 0)
put(0xE0, "QQQQII", 0x100000, 0x1000, 0x100000, 0x1000, 0, 16)
b[0x188:0x190] = b".text\0\0\0"; put(0x190, "IIIIIIHHI", 1, 0x1000, 0x200, 0x200, 0, 0, 0, 0, 0x60000020)
b[0x200] = 0xC3
open("before.exe", "wb").write(b); b[0x210] = 1; open("other.exe", "wb").write(b)
P
openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -days 2 -subj "/CN=TEST, NEVER TRUST" \
    -addext extendedKeyUsage=codeSigning 2>/dev/null
sign() { osslsigncode sign -certs cert.pem -key key.pem -h sha256 -in "$1" -out "$2"; }
sign before.exe after.exe
n=0
for v in before after other; do
    n=$((n + 1))
    cp $v.exe program.exe
    size=$(stat -c %s program.exe)
    printf '{"files":[{"path":"program.exe","sha256":"%s","size":"%s"}]}' "$(sha256sum program.exe | cut -c1-64)" "$size" >list.json
    cat >$v.wxs <<X
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="11111111-1111-4111-8111-111111111111" Name="Test" Language="1033" Version="1.0.0" Manufacturer="Test" UpgradeCode="22222222-2222-4222-8222-222222222222">
    <Package Id="33333333-3333-4333-8333-33333333333$n" InstallerVersion="500" Compressed="yes"/>
    <Media Id="1" Cabinet="files.cab" EmbedCab="yes"/>
    <Directory Id="TARGETDIR" Name="SourceDir"><Directory Id="DIR" Name="test">
      <Component Id="c0" Guid="44444444-4444-4444-8444-444444444444"><File Id="f0" Source="list.json"/></Component>
      <Component Id="c1" Guid="55555555-5555-4555-8555-555555555555"><File Id="f1" Source="program.exe"/></Component>
    </Directory></Directory>
    <Feature Id="Main" Level="1"><ComponentRef Id="c0"/><ComponentRef Id="c1"/></Feature>
  </Product>
</Wix>
X
    wixl -a x64 -o $v.msi $v.wxs
done
sign after.msi signed.msi
mv ./*.msi "$out"
rm -r "$work"
