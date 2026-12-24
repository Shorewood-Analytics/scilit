#!/usr/bin/env bash
# Builds the page that works without a server program, twice:
#   site/     for a ChatGPT site or any web server; it holds no script or style inside the page
#   lit.html  the same in one file, for a plugin page or for opening from disk
set -euo pipefail
cd "$(dirname "$0")"

need() {
  if ! command -v "$1" >/dev/null; then
    echo "$1 is missing. Get it with: $2" >&2
    exit 1
  fi
}
WASM_OPT=${WASM_OPT:-wasm-opt}
version=$(grep -A1 '^name = "wasm-bindgen"$' ../Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p')
bindgen="cargo install --locked wasm-bindgen-cli --version $version"
need cargo "the installer at https://rustup.rs"
need node "the installer at https://nodejs.org (version 20 or newer)"
need wasm-bindgen "$bindgen"
need "$WASM_OPT" "npm install --global binaryen (or set WASM_OPT to the place of wasm-opt)"
if [ "$(wasm-bindgen --version)" != "wasm-bindgen $version" ]; then
  echo "$(wasm-bindgen --version) does not fit the program, which needs $version. Get it with: $bindgen" >&2
  exit 1
fi
if [ ! -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ]; then
  echo "Rust cannot build for the web yet. Get what is missing with: rustup target add wasm32-unknown-unknown" >&2
  exit 1
fi

# Messages about faults name source files. Without this they would show the folders, and so the user name, of whoever builds.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$(cd .. && pwd)=litgraph"
built=$(cargo build --locked -p litgraph-wasm --target wasm32-unknown-unknown --profile release-wasm --message-format=json-render-diagnostics)
program=$(grep -o '"[^"]*/litgraph_wasm\.wasm"' <<<"$built" | tail -1 | tr -d '"')

rm -rf site lit.html
mkdir site
# The page can start the program again after a fault in it: --experimental-reset-state-function.
wasm-bindgen --target web --no-typescript --experimental-reset-state-function --out-dir site "$program"
"$WASM_OPT" -Oz site/litgraph_wasm_bg.wasm -o site/small.wasm
mv site/small.wasm site/litgraph_wasm_bg.wasm
cp page/index.html page/app.js ../page.css site/
node pack.mjs <<<"$built"

for f in site/litgraph_wasm_bg.wasm lit.html; do
  echo "$f: $(wc -c <"$f") bytes, $(gzip -9 -c "$f" | wc -c) when packed for sending"
done
