// 记下这次构建用的工具链版本，写成 JSON，供签名审批时的摘要与 build-info.json 引用。任何一个工具跑不起来或没有输出版本
// 都直接失败：排在编译之前，几秒就能发现，不用白编半小时。
// xwin 的 CRT 与 SDK 版本由 cargo-xwin 按 XWIN_ 开头的环境变量取，一并记下；同一个版本号下微软还会换补丁版的包，
// 缓存内容的摘要也记下，才说得清下到的是哪一份。
// 用法：node record-toolchain.mjs <输出文件> <xwin 缓存 crt、sdk 的 sha256>
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";

const PROBES = [
  ["node", "node", ["--version"]],
  ["pnpm", "pnpm", ["--version"]],
  ["rustc", "rustc", ["--version"]],
  ["cargo", "cargo", ["--version"]],
  ["cargo-xwin", "cargo", ["xwin", "--version"]],
  ["makensis", "makensis", ["-VERSION"]],
  ["clang", "clang", ["--version"]],
  ["lld-link", "lld-link", ["--version"]],
  ["nasm", "nasm", ["-v"]],
];

const [output, xwinCacheSha256, ...extra] = process.argv.slice(2);
if (output === undefined || output === "" || xwinCacheSha256 === undefined || extra.length > 0) {
  throw new Error("用法：record-toolchain.mjs <输出文件> <xwin 缓存 crt、sdk 的 sha256>");
}
if (!/^[0-9a-f]{64}$/.test(xwinCacheSha256)) {
  throw new Error(`xwin-toolchain-wait 没有给出 xwin 缓存摘要：${JSON.stringify(xwinCacheSha256)}`);
}

const tools = {};
for (const [name, command, args] of PROBES) {
  const first = execFileSync(command, args, { encoding: "utf8" }).trim().split("\n")[0].trim();
  if (first === "") throw new Error(`${command} ${args.join(" ")} 没有输出版本`);
  tools[name] = first;
}
const xwinEnv = Object.fromEntries(
  Object.entries(process.env)
    .filter(([key]) => key.startsWith("XWIN_"))
    .sort(([a], [b]) => (a < b ? -1 : 1)),
);
const toolchain = JSON.stringify({ tools, xwinEnv, xwinCacheSha256 }, null, 2);
writeFileSync(output, toolchain);
console.log(toolchain);
