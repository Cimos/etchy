#!/usr/bin/env bash
# Compares the schematic cases and the boards with real KiCad 9 and 10, in KiCad's own container
# images. CI runs this too. Needs docker and the musl target:
#   rustup target add x86_64-unknown-linux-musl
#
# The images have no Rust, so the tests are built here as static programs. The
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

# Optimised, because the boards take minutes otherwise.
build=(cargo test --release --locked -p etchy-convert --test real_kicad --test real_kicad_boards
  --no-run --target x86_64-unknown-linux-musl)
"${build[@]}"
programs=$("${build[@]}" --message-format=json 2>/dev/null |
  python3 -c 'import json, sys
for line in sys.stdin:
    program = json.loads(line).get("executable")
    if program:
        print(program)')
test "$(wc -w <<<"$programs")" = 2

for image in "${IMAGES[@]}"; do
  for program in $programs; do
    echo "== $image $(basename "$program")"
    demos=()
    # The demo boards take minutes, and their schematics do not.
    [[ $program == *real_kicad_boards* ]] ||
      demos=(-e ETCHY_KICAD_DEMOS=/usr/share/kicad/demos)
    docker run --rm --network none "${demos[@]}" \
      -e ETCHY_TEST_KICAD=1 -e ETCHY_CORPUS=/kicad/schematics -e ETCHY_BOARDS=/kicad \
      -v "$PWD/corpus/native/kicad:/kicad:ro" \
      -v "$program:/test_program:ro" \
      "$image" /test_program
  done
done
