#!/usr/bin/env bash
# 正式版的版本号不倒退，做法照 check-beta-version.sh：先对照香港正式版清单（客户端唯一会问的地方，还没有时 404，跳过），
# 再对照已有的 tag，清单被撤掉止血之后这一条照样挡得住倒退。
# tag 只比正式版形状的 v<X.Y.Z>：补丁可以在下一个基础号的测试版发出之后再发，v1.1.0-beta.1 按 semver 高于 1.0.1。
# stage 在传包之前跑它，upload-cn 在往 cn 传之前也跑：stable/ 下的对象禁止覆盖写、有锁，会在这里失败的运行不该先往桶里
# 留下删不掉的目录。
# 用法：bash check-stable-version.sh <版本> <香港正式版清单地址>
# tag 从 $GITHUB_SERVER_URL/$GITHUB_REPOSITORY 匿名列出。
set -euo pipefail

if [ "$#" -ne 2 ] || [ -z "$1" ] || [ -z "$2" ]; then
  echo "用法：check-stable-version.sh <版本> <香港正式版清单地址>" >&2
  exit 2
fi
version="$1"
manifest_url="$2"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

status="$(curl --silent --show-error --retry 3 --max-time 60 --output "$work/previous-hk.json" --write-out '%{http_code}' "$manifest_url")"
case "$status" in
  200)
    previous="$(node -e "
      const version = JSON.parse(require('fs').readFileSync(process.argv[1], 'utf8')).version;
      if (typeof version !== 'string') throw new Error('香港正式版清单里没有字符串形式的 version');
      process.stdout.write(version);
    " "$work/previous-hk.json")"
    order="$(node "$script_dir/dev-distribution.mjs" compare "$version" "$previous")"
    if [ "$order" != 1 ]; then
      echo "::error::版本号 $version 不比香港正式版清单上已发布的 $previous 新，正式版的包不会更新过去"
      exit 1
    fi
    ;;
  404) echo "香港机上还没有正式版清单，跳过" ;;
  *)
    echo "::error::读香港清单 $manifest_url 返回 HTTP $status"
    exit 1
    ;;
esac
git ls-remote --tags --refs "$GITHUB_SERVER_URL/$GITHUB_REPOSITORY.git" | cut -f2 | sed 's#^refs/tags/##' > "$work/tags.txt"
while IFS= read -r existing; do
  if [ "$existing" = "v$version" ]; then
    echo "::error::tag $existing 已经存在：这个版本发布过了"
    exit 1
  fi
  if [[ "$existing" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    order="$(node "$script_dir/dev-distribution.mjs" compare "$version" "${existing#v}" < /dev/null)"
    if [ "$order" != 1 ]; then
      echo "::error::版本号 $version 不比已有的正式版 tag $existing 新"
      exit 1
    fi
  fi
done < "$work/tags.txt"
echo "版本号 $version 比香港正式版清单和已有的正式版 tag 都新"
