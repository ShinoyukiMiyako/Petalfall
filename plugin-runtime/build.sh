#!/usr/bin/env bash
# 编出插件运行时的 WASM 模块：QuickJS-NG 引擎，加上 glue/ 下的宿主接口与嵌进去的 prelude.js。
# 产物是 out/petalfall-js.wasm 与同名的 .sha256，crates/petalfall-plugin 的测试读它。
#
# 只在 Linux 与 Windows 的 Git Bash 上运行。两边用同一版 wasi-sdk、同一份源码与同样的参数，产物要求逐字节相同；
# 工具与源码的版本和 SHA-256 钉在 versions.env，下载缓存在 .cache/，每次在 .cache/ 下新建临时目录解包、编译，
# 结束时删掉。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cache="$here/.cache"
out="$here/out"

fail() {
  echo "build.sh: $*" >&2
  exit 1
}

case "$(uname -s)" in
  Linux) platform=linux exe= ;;
  MINGW* | MSYS*) platform=windows exe=.exe ;;
  *) fail "不支持在 $(uname -s) 上构建。请在 Linux 或 Windows 的 Git Bash 中运行。" ;;
esac
[ "$(uname -m)" = x86_64 ] || fail "versions.env 只钉了 x86_64 的 wasi-sdk，当前机器是 $(uname -m)。"

. "$here/versions.env"
case "$platform" in
  linux) sdk_sha256="$WASI_SDK_LINUX_SHA256" ;;
  windows) sdk_sha256="$WASI_SDK_WINDOWS_SHA256" ;;
esac
sdk_dir="wasi-sdk-$WASI_SDK_VERSION-x86_64-$platform"
sdk_archive="$sdk_dir.tar.gz"
sdk_url="https://github.com/WebAssembly/wasi-sdk/releases/download/$WASI_SDK_TAG/$sdk_archive"
quickjs_archive="quickjs-ng-$QUICKJS_NG_TAG.tar.gz"
quickjs_url="https://github.com/quickjs-ng/quickjs/archive/refs/tags/$QUICKJS_NG_TAG.tar.gz"

# 缓存里没有就下载，有没有都核对 SHA-256。
fetch() {
  local url="$1" file="$2" sha256="$3"
  if [ ! -f "$cache/$file" ]; then
    echo "下载 $url"
    curl --fail --location --silent --show-error --retry 3 --output "$cache/$file.part" "$url"
    mv "$cache/$file.part" "$cache/$file"
  fi
  if ! (cd "$cache" && printf '%s  %s\n' "$sha256" "$file" | sha256sum --check --quiet -); then
    fail "$cache/$file 的 SHA-256 与 versions.env 不一致。如为下载不完整，请删除该文件后重新运行。"
  fi
}

mkdir -p "$cache" "$out"
fetch "$sdk_url" "$sdk_archive" "$sdk_sha256"
fetch "$quickjs_url" "$quickjs_archive" "$QUICKJS_NG_SHA256"

work="$(mktemp -d "$cache/build.XXXXXX")"
# 先退出临时目录再删：Windows 上删不掉进程当前所在的目录。
trap 'cd "$here" && rm -rf "$work"' EXIT
mkdir "$work/sdk" "$work/quickjs" "$work/runtime" "$work/obj"

# 压缩包都从标准输入喂给 tar：Windows 的路径带盘符冒号，作为文件名传给 tar 会被当成远程主机。
# wasi-sdk 只解出编译要用的部分。Windows 包里每个 clang 驱动名都是一份完整的可执行文件，全解开要写好几 GB；
# Linux 包里的可执行文件是动态链接的，要连 lib/ 下的共享库一起解开。
case "$platform" in
  linux) sdk_members=(bin/clang 'bin/clang-[0-9]*' bin/wasm-ld bin/lld bin/llvm-objdump 'lib/*') ;;
  windows) sdk_members=(bin/clang.exe bin/wasm-ld.exe bin/llvm-objdump.exe 'lib/clang/*') ;;
esac
sdk_members+=('share/wasi-sysroot/include/wasm32-wasip1/*' 'share/wasi-sysroot/lib/wasm32-wasip1/*')
tar -xzf - -C "$work/sdk" --strip-components=1 --wildcards "${sdk_members[@]/#/$sdk_dir/}" < "$cache/$sdk_archive"
tar -xzf - -C "$work/quickjs" --strip-components=1 < "$cache/$quickjs_archive"

# 统一成 LF：Windows 上按 CRLF 检出，prelude.js 经 #embed 原样嵌进模块，不统一的话两边产物不同。
for file in glue/runtime.c glue/wasi-stubs.c prelude.js; do
  tr -d '\r' < "$here/$file" > "$work/runtime/$(basename "$file")"
done

# 引擎本体的源文件以这个 tag 的 CMakeLists.txt 里 qjs_sources 为准。quickjs-libc.c（标准库与系统接口）
# 由另一个开关追加，不在这份列表里，也不编进来。
quickjs_sources=()
while IFS= read -r source; do
  quickjs_sources+=("$source")
done < <(tr -d '\r' < "$work/quickjs/CMakeLists.txt" | sed -n '/^set(qjs_sources$/,/^)$/s/^[[:space:]]*\([A-Za-z0-9_-]*\.c\)$/\1/p')
[ "${#quickjs_sources[@]}" -gt 0 ] || fail "没能从 CMakeLists.txt 读出 qjs_sources。"
for source in "${quickjs_sources[@]}"; do
  [ "$source" != quickjs-libc.c ] || fail "qjs_sources 里出现了 quickjs-libc.c，请核对这个版本的 CMakeLists.txt。"
done

# 编译器看到的路径：Windows 上是带盘符的写法。源码都用相对路径编译，前缀映射再把可能出现的绝对路径换成固定的名字。
case "$platform" in
  linux) work_native="$work" ;;
  windows) work_native="$(cygpath -m "$work")" ;;
esac

cd "$work"
cc="sdk/bin/clang$exe"
objdump="sdk/bin/llvm-objdump$exe"
"$cc" --version | sed -n 1p

# --no-default-config：不读 bin/ 下的 clang.cfg（没解出来），sysroot 在这里写明。
# -ffile-reproducible：__FILE__ 一律用目标平台的 /，Windows 与 Linux 上展开相同。
target_flags=(--no-default-config --target=wasm32-wasip1 --sysroot=sdk/share/wasi-sysroot)
cflags=(
  "${target_flags[@]}" -Oz -DNDEBUG
  -ffile-reproducible
  "-ffile-prefix-map=$work_native/quickjs=quickjs"
  "-ffile-prefix-map=$work_native/runtime=runtime"
  "-ffile-prefix-map=$work_native/sdk=wasi-sdk"
)
# QuickJS 自己的 CMake 对所有目标都加 _GNU_SOURCE 与 -funsigned-char，后者改变 char 的语义，必须一致。
quickjs_flags=(-D_GNU_SOURCE -funsigned-char)
glue_flags=(-std=gnu23 -Wall -Wextra -Werror -Iquickjs)

for source in "${quickjs_sources[@]}"; do
  "$cc" "${cflags[@]}" "${quickjs_flags[@]}" -c "quickjs/$source" -o "obj/${source%.c}.o"
done
for source in runtime.c wasi-stubs.c; do
  "$cc" "${cflags[@]}" "${quickjs_flags[@]}" "${glue_flags[@]}" -c "runtime/$source" -o "obj/${source%.c}.o"
done

# 导出与 abi::EXPORTS 一致；memory 是 wasm-ld 默认导出的线性内存，不经 --export。
# --stack-first：C 栈放在线性内存最前面，栈溢出越过地址 0 即陷入，而不是悄悄改写静态数据。
# 链接警告按错误处理：wasi-stubs.c 的签名与 wasi-libc 不一致时 wasm-ld 只报警告。
exports=(_initialize pf_alloc pf_free pf_boot pf_load pf_dispatch pf_resolve pf_output_ptr pf_output_len)
ldflags=(
  -mexec-model=reactor
  -Wl,--strip-all -Wl,--gc-sections -Wl,--fatal-warnings
  -Wl,--stack-first -Wl,-z,stack-size=1048576 -Wl,--max-memory=67108864
)
for name in "${exports[@]}"; do
  ldflags+=("-Wl,--export=$name")
done
objects=()
for source in "${quickjs_sources[@]}" runtime.c wasi-stubs.c; do
  objects+=("obj/${source%.c}.o")
done
"$cc" "${target_flags[@]}" "${ldflags[@]}" "${objects[@]}" -o petalfall-js.wasm

# 导入段必须恰好是宿主提供的 4 个函数。llvm-objdump 对链接好的模块不列导入，这里按格式解它导出的 IMPORT 段原始字节。
hex="$("$objdump" -s -j IMPORT petalfall-js.wasm | sed -n 's/^ [0-9a-f]\{4,\} \(.\{35\}\).*$/\1/p' | tr -d ' \n')"
[ -n "$hex" ] || fail "模块里没有导入段。"
pos=0
next_byte() {
  [ "$pos" -lt "${#hex}" ] || fail "导入段在第 $((pos / 2)) 字节处提前结束。"
  byte=$((16#${hex:pos:2}))
  pos=$((pos + 2))
}
next_uleb() {
  local shift=0
  uleb=0
  while :; do
    next_byte
    uleb=$((uleb | ((byte & 0x7f) << shift)))
    [ $((byte & 0x80)) -ne 0 ] || break
    shift=$((shift + 7))
  done
}
next_name() {
  next_uleb
  local escaped
  escaped="$(printf '%s' "${hex:pos:uleb * 2}" | sed 's/../\\x&/g')"
  name="$(printf '%b' "$escaped")"
  pos=$((pos + uleb * 2))
}
imports=()
next_uleb
count=$uleb
for ((i = 0; i < count; i++)); do
  next_name
  module="$name"
  next_name
  next_byte
  [ "$byte" -eq 0 ] || fail "导入 $module.$name 不是函数（种类 $byte）。"
  next_uleb
  imports+=("$module.$name")
done
[ "$pos" -eq "${#hex}" ] || fail "导入段末尾有多余的字节。"
actual="$(printf '%s\n' "${imports[@]}" | sort | tr '\n' ' ')"
expected="petalfall.host_call petalfall.interrupt petalfall.log petalfall.now_ms "
[ "$actual" = "$expected" ] || fail "模块的导入是 ${actual}，应恰好是 ${expected}。"

# 自己拼校验行：Git Bash 的 sha256sum 会在文件名前加二进制标记「*」，两个平台的 .sha256 文件就不一样了。
printf '%s  petalfall-js.wasm\n' "$(sha256sum < petalfall-js.wasm | cut -d ' ' -f 1)" > petalfall-js.wasm.sha256
mv petalfall-js.wasm petalfall-js.wasm.sha256 "$out/"
echo "导入：$actual"
echo "产物：$out/petalfall-js.wasm（$(wc -c < "$out/petalfall-js.wasm") 字节）"
cat "$out/petalfall-js.wasm.sha256"
