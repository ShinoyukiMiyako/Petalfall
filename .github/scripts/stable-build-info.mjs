// 写正式版的构建信息：build-info.json 随 Release 发出去留档，job summary 给签名前审批看，内容是同一份。
// 两个包的 sha256 另写成步骤输出，下游各作业按它核对下载到的字节。
// 用法：node stable-build-info.mjs，在仓库根目录跑，输入全部取自环境变量（见 need 的各处调用）；
// PR_NUMBER 与 NOTES 只在 RELEASE=true 时要，演练没有更新说明。
import { createHash } from "node:crypto";
import { appendFileSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename } from "node:path";

const CHANNELS = ["dev", "beta", "stable"];

function need(name) {
  const value = process.env[name];
  if (value === undefined || value === "") throw new Error(`缺环境变量 ${name}`);
  return value;
}

// 认不出说明上游步骤的输出改了名或改了形状，不能照着写进审批要看的摘要
function decimal(name) {
  const value = need(name);
  if (!/^(?:0|[1-9][0-9]*)$/.test(value)) throw new Error(`环境变量 ${name} 不是十进制整数：${value}`);
  return Number(value);
}

const sha256 = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");

const release = need("RELEASE") === "true";
const heads = JSON.parse(readFileSync(need("HEADS"), "utf8"));
for (const channel of CHANNELS) {
  if (heads[channel] === undefined) throw new Error(`heads 文件里没有 ${channel}`);
}
const [bootstrap, installer] = [need("BOOTSTRAP"), need("INSTALLER")].map((file) => ({
  name: basename(file),
  size: statSync(file).size,
  sha256: sha256(file),
}));
const info = {
  version: need("VERSION"),
  commit: need("GITHUB_SHA"),
  ref: need("GITHUB_REF"),
  run: `${need("GITHUB_SERVER_URL")}/${need("GITHUB_REPOSITORY")}/actions/runs/${need("GITHUB_RUN_ID")}/attempts/${need("GITHUB_RUN_ATTEMPT")}`,
  packages: { bootstrap, installer },
  payload: { magic: need("PAYLOAD_MAGIC"), dataFormat: decimal("PAYLOAD_DATA_FORMAT"), caps: decimal("PAYLOAD_CAPS") },
  // 还没有上一个正式版、它的 tag 不在了时，不倒退的检查跳过，这里照实写跳过
  previousStableDataFormat: need("PREVIOUS_DATA_FORMAT") === "skipped" ? "skipped" : decimal("PREVIOUS_DATA_FORMAT"),
  heads: Object.fromEntries(CHANNELS.map((channel) => [channel, heads[channel]])),
  lockfiles: Object.fromEntries(["Cargo.lock", "app/pnpm-lock.yaml"].map((file) => [file, sha256(file)])),
  tauriCli: need("CLI_VERSION"),
  toolchain: JSON.parse(readFileSync(need("TOOLCHAIN"), "utf8")),
};
if (release) info.pullRequest = decimal("PR_NUMBER");
writeFileSync(need("BUILD_INFO"), `${JSON.stringify(info, null, 2)}\n`);
appendFileSync(need("GITHUB_OUTPUT"), `bootstrap-sha256=${bootstrap.sha256}\ninstaller-sha256=${installer.sha256}\n`);

const row = (key, value) => `| ${key} | \`${value}\` |`;
const lines = [
  release ? `## 正式版 ${info.version}` : `## 正式版演练构建 ${info.version}（不签名、不发布）`,
  "",
  "| 项 | 值 |",
  "| --- | --- |",
  row("版本", info.version),
  row("提交", info.commit),
  row("分支", info.ref),
  row(`引导程序 ${bootstrap.name}（${bootstrap.size} 字节）`, bootstrap.sha256),
  row(`NSIS 包 ${installer.name}（${installer.size} 字节）`, installer.sha256),
  row("载荷头 magic", info.payload.magic),
  row("本包的数据格式号", info.payload.dataFormat),
  row(
    "上一个正式版的数据格式号",
    info.previousStableDataFormat === "skipped" ? "跳过，原因见「读出各通道已发布的版本」一步的 notice" : info.previousStableDataFormat,
  ),
  row("载荷头能力位 caps", info.payload.caps),
  ...Object.entries(info.lockfiles).map(([file, hash]) => row(file, hash)),
  row("签名 CLI", `@tauri-apps/cli ${info.tauriCli}`),
  "",
  "### 各通道已发布的版本（只算验得过签名的）",
  "",
  "| 通道 | 版本与来源 |",
  "| --- | --- |",
  ...CHANNELS.map((channel) => {
    const head = info.heads[channel];
    return row(channel, head === null ? "没有验得过的发布" : `${head.version}，来源 ${head.source}`);
  }),
  "",
  "### 工具链",
  "",
  "| 工具 | 版本 |",
  "| --- | --- |",
  ...Object.entries(info.toolchain.tools).map(([name, version]) => row(name, version)),
  ...Object.entries(info.toolchain.xwinEnv).map(([name, value]) => row(name, value)),
  row("xwin 缓存 crt、sdk 摘要", info.toolchain.xwinCacheSha256),
];
if (release) {
  // 原文放进代码块，审批时看到的就是发出去的字节，不经 Markdown 渲染；围栏比正文里最长的一串反引号还长一个
  const notes = readFileSync(need("NOTES"), "utf8");
  const longest = Math.max(0, ...[...notes.matchAll(/`+/g)].map((match) => match[0].length));
  const fence = "`".repeat(Math.max(3, longest + 1));
  lines.push("", `### 更新说明（取自 PR #${info.pullRequest}）`, "", fence, notes, fence);
}
appendFileSync(need("GITHUB_STEP_SUMMARY"), `${lines.join("\n")}\n`);
console.log(JSON.stringify(info, null, 2));
