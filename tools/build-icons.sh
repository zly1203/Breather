#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

icons=src-tauri/icons
build_dir=$(mktemp -d /tmp/breather-icons.XXXXXXXX)
trap 'rm -r -- "$build_dir"' EXIT

# librsvg blocks file references outside the SVG directory. Inline the
# original PNG in the render stream only; both SVGs reference one master.
render() {
  node -e '
    const fs = require("node:fs");
    const svg = fs.readFileSync(process.argv[1], "utf8");
    const png = fs.readFileSync("docs/sprout-v2.png").toString("base64");
    const ref = "../../docs/sprout-v2.png";
    if (!svg.includes(ref)) throw Error("Missing sprout reference");
    process.stdout.write(svg.replace(ref, "data:image/png;base64," + png));
  ' "$icons/$1.svg" | rsvg-convert -w "$2" -o "$build_dir/$1.png"
}

render app-icon 1024
render tray-icon 352
npm run --silent tauri -- icon "$build_dir/app-icon.png" -o "$build_dir/app"
npm run --silent tauri -- icon "$build_dir/tray-icon.png" --png 44 -o "$build_dir/tray"

# Tauri emits the same ICNS entries in arbitrary order. Sort whole entries
# (never re-encode the images) so rebuilding does not dirty icon.icns.
node -e '
  const fs = require("node:fs");
  const data = fs.readFileSync(process.argv[1]);
  const entries = [];
  for (let pos = 8, end; pos < data.length; pos = end) {
    end = pos + data.readUInt32BE(pos + 4);
    if (end < pos + 8 || end > data.length) throw Error("Invalid ICNS entry");
    entries.push(data.subarray(pos, end));
  }
  fs.writeFileSync(process.argv[1], Buffer.concat([data.subarray(0, 8), ...entries.sort(Buffer.compare)]));
' "$build_dir/app/icon.icns"

# Keep only the existing desktop assets; no mobile or store icon sets.
cp "$build_dir/tray/44x44.png" "$icons/tray-icon.png"
cp "$build_dir/app/"{32x32.png,128x128.png,128x128@2x.png,icon.png,icon.icns,icon.ico} "$icons/"
