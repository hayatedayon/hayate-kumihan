#!/usr/bin/env bash
# CI が使う検査の道具を、公式の GitHub のリリースから入れる。
#
#   tools/install-ci-tools.sh betterleaks actionlint shellcheck zizmor
#   TOOLS_DIR=/置き場所 tools/install-ci-tools.sh zizmor     (既定は .tools/bin/)
#
# 取ってくるのは、下に固定した版の資産だけで、SHA-256 が合わなければ置かずに失敗する。
# 第三者の GitHub Action は使わない。上げるときは、版・資産の名前・SHA-256 を一緒に直す
# (betterleaks と actionlint はリリースの checksums.txt、zizmor と shellcheck は GitHub が
# リリースの資産に付ける digest と照合する)。linux の x86_64 だけに対応する。
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "使い方: $0 <道具>... (betterleaks actionlint shellcheck zizmor)" >&2
  exit 2
fi
if [ "$(uname -s)-$(uname -m)" != "Linux-x86_64" ]; then
  echo "linux の x86_64 だけに対応しています。公式のリリースから手で入れてください。" >&2
  exit 2
fi

dir=${TOOLS_DIR:-.tools/bin}
mkdir -p "$dir"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# 道具ごとに、リリースの URL・SHA-256・アーカイブの中の実行ファイルの場所を決める。
install_one() {
  local name=$1 repo tag asset sha member
  case "$name" in
    betterleaks)
      repo=betterleaks/betterleaks
      tag=v1.10.0
      asset=betterleaks_1.10.0_linux_x64.tar.gz
      sha=9d9ad503cd5d80d18a939352266c3fcca52f10da9b83cd5cfe646989b13940fe
      member=betterleaks
      ;;
    actionlint)
      repo=rhysd/actionlint
      tag=v1.7.12
      asset=actionlint_1.7.12_linux_amd64.tar.gz
      sha=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
      member=actionlint
      ;;
    shellcheck)
      repo=koalaman/shellcheck
      tag=v0.11.0
      asset=shellcheck-v0.11.0.linux.x86_64.tar.xz
      sha=8c3be12b05d5c177a04c29e3c78ce89ac86f1595681cab149b65b97c4e227198
      member=shellcheck-v0.11.0/shellcheck
      ;;
    zizmor)
      repo=zizmorcore/zizmor
      tag=v1.32.0
      asset=zizmor-x86_64-unknown-linux-gnu.tar.gz
      sha=bb110cc765eca9cd7efb2e284a956be5974c60027b0970f16397d86208a9957b
      member=zizmor
      ;;
    *)
      echo "$name: 知らない道具です (betterleaks actionlint shellcheck zizmor)" >&2
      exit 2
      ;;
  esac

  local url="https://github.com/$repo/releases/download/$tag/$asset"
  echo "$name $tag: $url"
  curl --fail --location --silent --show-error --output "$work/$asset" "$url"
  if ! echo "$sha  $work/$asset" | sha256sum --check --status; then
    echo "$name: SHA-256 が合いません。置きません。" >&2
    echo "  期待: $sha" >&2
    echo "  実際: $(sha256sum "$work/$asset" | cut -d' ' -f1)" >&2
    exit 1
  fi
  mkdir "$work/$name"
  tar -xf "$work/$asset" -C "$work/$name"
  install -m 0755 "$work/$name/$member" "$dir/$name"
  echo "  SHA-256 が合いました。$dir/$name に置きました"
}

for tool in "$@"; do
  install_one "$tool"
done
