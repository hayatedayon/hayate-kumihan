#!/usr/bin/env bash
# 公開 API の一覧（docs/public-api.txt）と、`serde` の機能を入れた時に `Serialize`・`Deserialize` を
# 持つ型の一覧（docs/public-api-serde.txt）を作る、または今の API と突き合わせる。
#   tools/public-api.sh          2 つの一覧を書き出す
#   tools/public-api.sh --check  書き出さずに、2 つの一覧と今の API を比べる（差があれば失敗）
# rustdoc の JSON 出力は nightly の機能なので、安定版の rustc には RUSTC_BOOTSTRAP=1 を渡して使う。
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
target="${CARGO_TARGET_DIR:-$root/target}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 残りの引数は cargo に渡す。`--serde` は一覧の道具に渡す。
list() {
    local package="$1" json="$2" mode=()
    shift 2
    if [ "${1:-}" = "--serde" ]; then
        mode=(--serde)
        shift
    fi
    CARGO_TARGET_DIR="$target" RUSTC_BOOTSTRAP=1 cargo +1.96 rustdoc --locked -p "$package" --lib "$@" \
        -- -Z unstable-options --output-format json >/dev/null
    echo "# $package"
    python3 -I tools/public_api.py "$target/doc/$json" ${mode[@]+"${mode[@]}"}
}

out="$work/public-api.txt"
{
    list hayate-kumihan hayate_kumihan.json
    list hayate-kumihan-render-tiny-skia hayate_kumihan_render_tiny_skia.json
} >"$out"

serde="$work/public-api-serde.txt"
list hayate-kumihan hayate_kumihan.json --serde --features serde >"$serde"

if [ "${1:-}" = "--check" ]; then
    status=0
    diff -u docs/public-api.txt "$out" || status=1
    diff -u docs/public-api-serde.txt "$serde" || status=1
    exit "$status"
else
    cp "$out" docs/public-api.txt
    cp "$serde" docs/public-api-serde.txt
fi
