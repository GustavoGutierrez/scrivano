#!/usr/bin/env bash
set -euo pipefail

# Scrivano for Google Meet — package for the Chrome Web Store.
# Builds dist/scrivano-meet-v{VERSION}.zip with only the files the extension needs
# (explicit INCLUDE allow-list). Publishing is manual: upload the zip in the Chrome Web
# Store dashboard. No credentials are used or needed here.

ROOT="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$ROOT/../.." && pwd)"
DIST="$ROOT/dist"
VERSION=$(node -e "process.stdout.write(JSON.parse(require('fs').readFileSync(process.argv[1],'utf8')).version)" "$ROOT/manifest.json")
ZIP="$DIST/scrivano-meet-v${VERSION}.zip"

echo "=== Packaging Scrivano for Google Meet v${VERSION} ==="

rm -rf "$DIST"
mkdir -p "$DIST/stage"

# Files and directories that go into the package (nothing else: no tests, no docs).
INCLUDE=(
    manifest.json
    src/
    images/
    _locales/
)

echo "Including:"
for item in "${INCLUDE[@]}"; do
    echo "  $item"
    cp -R "$ROOT/$item" "$DIST/stage/$item"
done
cp "$REPO/LICENSE" "$DIST/stage/LICENSE"
echo "  LICENSE"

# The Chrome Web Store rejects a manifest with "key" (it assigns the item's key itself).
# The key only pins the ID of the unpacked extension during development.
node -e "
const fs = require('fs');
const p = process.argv[1];
const m = JSON.parse(fs.readFileSync(p, 'utf8'));
delete m.key;
fs.writeFileSync(p, JSON.stringify(m, null, 2) + '\n');
" "$DIST/stage/manifest.json"
echo "  (manifest \"key\" removed for the store)"

# Never ship a private key or secrets, even by accident.
if grep -rIl -e "PRIVATE KEY" "$DIST/stage" >/dev/null 2>&1 \
    || find "$DIST/stage" \( -name '*.pem' -o -name '*.key' -o -name '.env*' -o -name '*.crx' \) | grep -q .; then
    echo "ERROR: secret-looking file in the package; aborting." >&2
    exit 1
fi

(cd "$DIST/stage" && zip -r -X "$ZIP" . -x "*.DS_Store" -x "*/.gitkeep" -x "*/Thumbs.db" >/dev/null)
rm -rf "$DIST/stage"

echo ""
echo "=== Done ==="
echo "Package: $ZIP"
ls -lh "$ZIP"
