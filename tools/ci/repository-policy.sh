#!/usr/bin/env bash
set -euo pipefail

repo_root="$(git rev-parse --show-toplevel)"
cd "$repo_root"

package_version="$(node -p "require('./package.json').version")"
lock_version="$(node -p "require('./package-lock.json').packages[''].version")"
tauri_version="$(node -p "require('./src-tauri/tauri.conf.json').version")"
cargo_version="$(awk '
  /^\[package\]$/ { in_package = 1; next }
  /^\[/ { in_package = 0 }
  in_package && /^version = / { gsub(/[\" ]/, "", $3); print $3; exit }
' src-tauri/Cargo.toml)"

if [[ -z "$package_version" || "$package_version" != "$lock_version" || "$package_version" != "$tauri_version" || "$package_version" != "$cargo_version" ]]; then
  echo "Version mismatch: package=$package_version lock=$lock_version tauri=$tauri_version cargo=$cargo_version" >&2
  exit 1
fi

node -e "const p=require('./package.json'); if (p.private !== true) throw new Error('package.json must remain private')"
test -s LICENSE
test -s INDIVIDUAL-USE.md
test -s ui/fonts/OFL.txt
grep -q '^license-file = "../LICENSE"$' src-tauri/Cargo.toml
test -s package-lock.json
test -s src-tauri/Cargo.lock

while IFS= read -r file; do
  node --check "$file"
done < <(git ls-files '*.js')

while IFS= read -r file; do
  bash -n "$file"
done < <(git ls-files '*.sh')

# This is a deliberately small backstop, not a replacement for GitHub secret
# scanning. Keep release credentials only in GitHub Actions secrets.
secret_pattern='(-----BEGIN [A-Z ]*PRIVATE KEY-----|AKIA[0-9A-Z]{16}|ghp_[A-Za-z0-9]{36}|sk-[A-Za-z0-9]{32,}|xox[baprs]-[A-Za-z0-9-]{20,})'
if git grep -nEI "$secret_pattern" -- ':!package-lock.json'; then
  echo "Potential credential material found in tracked files." >&2
  exit 1
fi

policy_tmp="$(mktemp -d)"
trap 'rm -rf -- "$policy_tmp"' EXIT
npm_config_cache="$policy_tmp/npm-cache" npm pack --dry-run --json >/dev/null
cargo metadata --manifest-path src-tauri/Cargo.toml --locked --no-deps --format-version 1 >/dev/null
git diff --check

echo "Repository policy checks passed for version $package_version."
