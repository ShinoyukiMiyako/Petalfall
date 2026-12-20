// 签名审批时看的摘要与随 Release 发出的 build-info.json 都出自 stable-build-info.mjs，这里真跑一遍，核对两份产物。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./stable-build-info.mjs", import.meta.url));
const SERVER = "https://github.com";
const REPO = "ShinoyukiMiyako/Petalfall";
const root = mkdtempSync(join(tmpdir(), "stable-build-info-"));
after(() => rmSync(root, { recursive: true, force: true }));
let nextCase = 0;

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

describe("stable-build-info.mjs", () => {
  const SHA = randomBytes(20).toString("hex");
  const HEADS = {
    dev: { version: "1.1.0-dev.98", source: "hk" },
    beta: { version: "1.0.0-beta.7", source: "release:v1.0.0-beta.7" },
    stable: null,
  };
  const TOOLCHAIN = { tools: { node: "v24.1.0", rustc: "rustc 1.99.1" }, xwinEnv: { XWIN_VERSION: "17" }, xwinCacheSha256: "c".repeat(64) };
  const NOTES = "首个正式版。\n\n```text\n示例\n```";

  function setup() {
    const dir = join(root, String(nextCase++));
    mkdirSync(dir);
    const write = (name, content) => {
      writeFileSync(join(dir, name), content);
      return join(dir, name);
    };
    mkdirSync(join(dir, "app"));
    const files = { bootstrap: randomBytes(64), installer: randomBytes(32), cargoLock: randomBytes(16), pnpmLock: randomBytes(16) };
    write("Cargo.lock", files.cargoLock);
    write(join("app", "pnpm-lock.yaml"), files.pnpmLock);
    const env = {
      ...process.env,
      GITHUB_SHA: SHA,
      GITHUB_REF: "refs/heads/main",
      GITHUB_SERVER_URL: SERVER,
      GITHUB_REPOSITORY: REPO,
      GITHUB_RUN_ID: "4242",
      GITHUB_RUN_ATTEMPT: "2",
      GITHUB_OUTPUT: write("output", ""),
      GITHUB_STEP_SUMMARY: write("summary.md", ""),
      VERSION: "1.0.0",
      CLI_VERSION: "2.12.0",
      BOOTSTRAP: write("Petalfall-Installer-1.0.0-x64.exe", files.bootstrap),
      INSTALLER: write("Petalfall_1.0.0_x64-setup.exe", files.installer),
      TOOLCHAIN: write("toolchain.json", JSON.stringify(TOOLCHAIN)),
      HEADS: write("heads.json", JSON.stringify(HEADS)),
      PREVIOUS_DATA_FORMAT: "skipped",
      PAYLOAD_MAGIC: "PFSETUP2",
      PAYLOAD_DATA_FORMAT: "2",
      PAYLOAD_CAPS: "1",
      BUILD_INFO: join(dir, "build-info.json"),
      RELEASE: "true",
      PR_NUMBER: "77",
      NOTES: write("release-notes.md", NOTES),
    };
    const run = (extra = {}) => spawnSync(process.execPath, [SCRIPT], { encoding: "utf8", cwd: dir, env: { ...env, ...extra } });
    const read = (name) => readFileSync(join(dir, name), "utf8");
    return { run, read, files };
  }

  it("发布时写出构建信息、两个包的 sha256 输出，摘要里带更新说明原文", () => {
    const { run, read, files } = setup();
    const result = run();
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(read("build-info.json")), {
      version: "1.0.0",
      commit: SHA,
      ref: "refs/heads/main",
      run: `${SERVER}/${REPO}/actions/runs/4242/attempts/2`,
      packages: {
        bootstrap: { name: "Petalfall-Installer-1.0.0-x64.exe", size: 64, sha256: sha256(files.bootstrap) },
        installer: { name: "Petalfall_1.0.0_x64-setup.exe", size: 32, sha256: sha256(files.installer) },
      },
      payload: { magic: "PFSETUP2", dataFormat: 2, caps: 1 },
      previousStableDataFormat: "skipped",
      heads: HEADS,
      lockfiles: { "Cargo.lock": sha256(files.cargoLock), "app/pnpm-lock.yaml": sha256(files.pnpmLock) },
      tauriCli: "2.12.0",
      toolchain: TOOLCHAIN,
      pullRequest: 77,
    });
    assert.equal(read("output"), `bootstrap-sha256=${sha256(files.bootstrap)}\ninstaller-sha256=${sha256(files.installer)}\n`);
    const summary = read("summary.md");
    assert.ok(summary.startsWith("## 正式版 1.0.0\n"), summary);
    assert.ok(summary.includes(`| 引导程序 Petalfall-Installer-1.0.0-x64.exe（64 字节） | \`${sha256(files.bootstrap)}\` |\n`), summary);
    assert.ok(summary.includes("| dev | `1.1.0-dev.98，来源 hk` |\n| beta | `1.0.0-beta.7，来源 release:v1.0.0-beta.7` |\n| stable | `没有验得过的发布` |\n"), summary);
    // 说明里有三个反引号的代码块，围栏要更长才包得住
    assert.ok(summary.endsWith(`### 更新说明（取自 PR #77）\n\n\`\`\`\`\n${NOTES}\n\`\`\`\`\n`), summary);
  });

  it("演练时不要 PR 编号与更新说明，摘要写明不签名、不发布", () => {
    const { run, read } = setup();
    const result = run({ RELEASE: "false", PR_NUMBER: "", NOTES: "", PREVIOUS_DATA_FORMAT: "2" });
    assert.equal(result.status, 0, result.stderr);
    const info = JSON.parse(read("build-info.json"));
    assert.equal("pullRequest" in info, false);
    assert.equal(info.previousStableDataFormat, 2);
    const summary = read("summary.md");
    assert.ok(summary.startsWith("## 正式版演练构建 1.0.0（不签名、不发布）\n"), summary);
    assert.equal(summary.includes("### 更新说明"), false);
  });

  it("上游步骤没交出该有的值时失败，不写构建信息", () => {
    for (const [extra, message] of [
      [{ PAYLOAD_MAGIC: "" }, "缺环境变量 PAYLOAD_MAGIC"],
      [{ PREVIOUS_DATA_FORMAT: "null" }, "环境变量 PREVIOUS_DATA_FORMAT 不是十进制整数：null"],
      [{ PR_NUMBER: "" }, "缺环境变量 PR_NUMBER"],
    ]) {
      const { run, read } = setup();
      const result = run(extra);
      assert.notEqual(result.status, 0, message);
      assert.ok(result.stderr.includes(message), result.stderr);
      assert.throws(() => read("build-info.json"), { code: "ENOENT" });
      assert.equal(read("output"), "");
    }
  });
});
