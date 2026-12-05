#!/usr/bin/env bash
# 由 action.yml 的「在后台安装系统包与 Rust 工具链」在后台启动；版本都取那一步的环境变量，改版本只改 action.yml。
set -euo pipefail

sudo apt-get -o Acquire::Retries=3 update -q
sudo apt-get -o Acquire::Retries=3 install -y -q --no-install-recommends \
  "nsis=$NSIS_VERSION" \
  "nasm=$NASM_VERSION" \
  "clang-$LLVM_MAJOR=$LLVM_VERSION" \
  "lld-$LLVM_MAJOR=$LLVM_VERSION" \
  "llvm-$LLVM_MAJOR=$LLVM_VERSION"
