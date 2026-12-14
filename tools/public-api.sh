#!/usr/bin/env bash
# 公開 API の一覧（docs/public-api.txt）を作る、または今の API と突き合わせる。
#   tools/public-api.sh          一覧を docs/public-api.txt に書き出す
#   tools/public-api.sh --check  書き出さずに、docs/public-api.txt と今の API を比べる（差があれば失敗）
# rustdoc の JSON 出力は nightly の機能なので、安定版の rustc には RUSTC_BOOTSTRAP=1 を渡して使う。
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
target="${CARGO_TARGET_DIR:-$root/target}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

list() {
    local package="$1" json="$2"
    CARGO_TARGET_DIR="$target" RUSTC_BOOTSTRAP=1 cargo +1.96 rustdoc --locked -p "$package" --lib \
        -- -Z unstable-options --output-format json >/dev/null
    echo "# $package"
    python3 -I tools/public_api.py "$target/doc/$json"
}

out="$work/public-api.txt"
{
    list hayate-kumihan hayate_kumihan.json
    list hayate-kumihan-render-tiny-skia hayate_kumihan_render_tiny_skia.json
} >"$out"

if [ "${1:-}" = "--check" ]; then
    diff -u docs/public-api.txt "$out"
else
    cp "$out" docs/public-api.txt
fi
