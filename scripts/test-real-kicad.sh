#!/usr/bin/env bash
# Compares the schematic cases with real KiCad 9 and 10, in KiCad's own container
# images. CI runs this too. Needs docker and the musl target:
#   rustup target add x86_64-unknown-linux-musl
#
# The images have no Rust, so the test is built here as a static program. The
# cases are mounted read-only and the container has no network.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned by digest, so a new image can't change a result by itself. To move on,
# run `docker pull kicad/kicad:10.0` and copy the digest it prints.
IMAGES=(
  # 9.0.9
  kicad/kicad:9.0@sha256:e638b79b0321f29395a5b783e94bb9f3c73303e8da15da27b8f5cb4b67a37729
  # 10.0.9
  kicad/kicad:10.0@sha256:a76312572fee46b01e877c387935de542c5715d5c538ae7a6b3557663e92cc10
)

build=(cargo test --locked -p etchy-convert --test real_kicad --no-run
  --target x86_64-unknown-linux-musl)
"${build[@]}"
test_program=$("${build[@]}" --message-format=json 2>/dev/null |
  python3 -c 'import json, sys
for line in sys.stdin:
    program = json.loads(line).get("executable")
    if program:
        print(program)')
test -x "$test_program"

for image in "${IMAGES[@]}"; do
  echo "== $image"
  docker run --rm --network none \
    -e ETCHY_TEST_KICAD=1 -e ETCHY_CORPUS=/schematics \
    -e ETCHY_KICAD_DEMOS=/usr/share/kicad/demos \
    -v "$PWD/corpus/native/kicad/schematics:/schematics:ro" \
    -v "$test_program:/real_kicad:ro" \
    "$image" /real_kicad
done
