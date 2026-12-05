#!/usr/bin/env bash
# 由 action.yml 的「在后台安装系统包与 Rust 工具链」在后台启动；版本与 XWIN_ 配置都取那一步的环境变量，改版本只改 action.yml。
# 工作目录是工作区，下面核对 rustc 时以后仓库加了 rust-toolchain.toml，取到的就是它指定的那个，和钉的对不上要在这里失败。
set -euo pipefail

rustup toolchain install "$RUST_VERSION" --profile minimal --target x86_64-pc-windows-msvc --no-self-update
rustup default "$RUST_VERSION"
actual="$(rustc --version)"
case "$actual" in
  "rustc $RUST_VERSION "*) ;;
  *)
    echo "::error::工作区里的 rustc 是 $actual，钉的是 $RUST_VERSION"
    exit 1
    ;;
esac

# 设了 CARGO_TARGET_DIR 时 cargo install 会把编译产物写进去，和启动器的构建缓存混在一起；去掉它就用一次性的临时目录。
# 安装记录先存进变量再查：直接接 grep -q 会提前关管道，cargo 收到 SIGPIPE，在 pipefail 下明明装对了也判失败。
env -u CARGO_TARGET_DIR cargo install --locked --version "$CARGO_XWIN_VERSION" cargo-xwin
installed="$(cargo install --list)"
if ! grep -qxF "cargo-xwin v$CARGO_XWIN_VERSION:" <<< "$installed"; then
  echo "::error::cargo install 的记录里没有 cargo-xwin v$CARGO_XWIN_VERSION"
  exit 1
fi

cargo xwin cache xwin
