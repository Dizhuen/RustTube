#!/usr/bin/env bash
set -euo pipefail

BIN_PATH="${1:?Usage: build-ipk.sh <binary> <out-dir>}"
OUT_DIR="${2:-dist}"
mkdir -p "${OUT_DIR}"
OUT_DIR="$(cd "${OUT_DIR}" && pwd)"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
APP_ID="com.rusttube.app"

VERSION="${RUSTTUBE_APP_VERSION:-}"
if [[ -z "${VERSION}" ]]; then
  VERSION="$(python3 - "${REPO_ROOT}/Cargo.toml" "${SCRIPT_DIR}/appinfo.json" << 'PYVER'
import json, re, sys
cargo_text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r'(?m)^\s*version\s*=\s*"([^"]+)"', cargo_text)
if m:
    print(m.group(1))
else:
    print(json.load(open(sys.argv[2], encoding="utf-8"))["version"])
PYVER
)"
fi
IPK_NAME="${APP_ID}_${VERSION}_arm.ipk"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
APP_DIR="${STAGE}/data/usr/palm/applications/${APP_ID}"
mkdir -p "${APP_DIR}/lib" "${STAGE}/control"

cp "${BIN_PATH}" "${APP_DIR}/rusttube"
chmod 755 "${APP_DIR}/rusttube"

python3 - "${SCRIPT_DIR}/appinfo.json" "${APP_DIR}/appinfo.json" "${VERSION}" << 'PYAPP'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
data["version"] = sys.argv[3]
with open(sys.argv[2], "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2, ensure_ascii=False)
    f.write("\n")
PYAPP

if [[ -f /etc/ssl/certs/ca-certificates.crt ]]; then
  cp /etc/ssl/certs/ca-certificates.crt "${APP_DIR}/cacert.pem"
elif [[ -f "${SCRIPT_DIR}/cacert.pem" ]]; then
  cp "${SCRIPT_DIR}/cacert.pem" "${APP_DIR}/cacert.pem"
fi

if [[ -n "${WEBOS_SYSROOT:-}" && -d "${WEBOS_SYSROOT}/usr/lib" ]]; then
  for lib in libcurl.so.4 libssl.so.1.1 libcrypto.so.1.1; do
    if [[ -f "${WEBOS_SYSROOT}/usr/lib/${lib}" ]]; then
      cp -L "${WEBOS_SYSROOT}/usr/lib/${lib}" "${APP_DIR}/lib/${lib}"
    fi
  done
fi

python3 - "${SCRIPT_DIR}" "${APP_DIR}" << 'PYEOF'
import os, shutil, sys, struct, zlib
src_dir, dst_dir = sys.argv[1], sys.argv[2]

def write_png(path, w, h, fn):
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        for x in range(w):
            raw.extend(fn(x, y, w, h))
    def ch(t, b):
        return struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b) & 0xffffffff)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", ihdr) + ch(b"IDAT", zlib.compress(bytes(raw), 6)) + ch(b"IEND", b""))

def px(x, y, w, h):
    cx, cy, bw, bh = w / 2.0, h / 2.0, w * 0.72, h * 0.50
    rx, ry, rad = bw * 0.5, bh * 0.5, min(w, h) * 0.14
    dx, dy = abs(x + 0.5 - cx) - (rx - rad), abs(y + 0.5 - cy) - (ry - rad)
    if (max(dx, 0.0) ** 2 + max(dy, 0.0) ** 2) ** 0.5 + min(max(dx, dy), 0.0) - rad > 0.0:
        return (15, 15, 15, 255)
    tx, ty = (x + 0.5 - cx) / (bw * 0.22), (y + 0.5 - cy) / (bh * 0.28)
    return (241, 241, 241, 255) if (-0.7 <= tx <= 1.0 and abs(ty) <= (1.0 - tx) * 0.58) else (255, 0, 0, 255)

for fname, (w, h) in [("icon.png", (80, 80)), ("largeIcon.png", (130, 130)), ("splash.png", (1920, 1080))]:
    existing = os.path.join(src_dir, fname)
    target = os.path.join(dst_dir, fname)
    if os.path.exists(existing):
        shutil.copy2(existing, target)
    else:
        write_png(target, w, h, px)
PYEOF

cat > "${STAGE}/control/control" << CTRL_EOF
Package: ${APP_ID}
Version: ${VERSION}
Section: misc
Priority: optional
Architecture: arm
Installed-Size: $(du -sk "${STAGE}/data" | cut -f1)
Maintainer: Dizhuen
Description: RustTube - Native ad-free YouTube TV client with SponsorBlock for LG webOS 3.5+
webOS-Package-Format-Version: 2
webOS-Packager-Version: 1.0.0
CTRL_EOF

echo "2.0" > "${STAGE}/debian-binary"
tar -C "${STAGE}/control" -czf "${STAGE}/control.tar.gz" ./control
tar -C "${STAGE}/data" -czf "${STAGE}/data.tar.gz" ./usr
(cd "${STAGE}" && ar rcs "${OUT_DIR}/${IPK_NAME}" debian-binary control.tar.gz data.tar.gz)

SHA256="$(sha256sum "${OUT_DIR}/${IPK_NAME}" | awk '{print $1}')"
cat > "${OUT_DIR}/repo.json" << REPO_EOF
{
  "id": "${APP_ID}",
  "version": "${VERSION}",
  "type": "native",
  "title": "RustTube",
  "ipkHash": { "sha256": "${SHA256}" }
}
REPO_EOF
echo "Built ${OUT_DIR}/${IPK_NAME} (sha256: ${SHA256})"
