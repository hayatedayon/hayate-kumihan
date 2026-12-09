#!/bin/sh
# Regenerate the self-made AVIF test fixture (gradient pattern,
# no third-party material). Requires ffmpeg with libaom-av1.
set -eu
cd "$(dirname "$0")/.."
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "gradients=s=64x48:c0=0x2040c0:c1=0xff8040:c2=0x20c040:c3=0xffffff:x0=0:y0=0:x1=64:y1=48:d=1" \
  -frames:v 1 -c:v libaom-av1 -still-picture 1 -cpu-used 8 -crf 30 \
  -pix_fmt yuv420p crates/kumihan/tests/fixtures/sample.avif
