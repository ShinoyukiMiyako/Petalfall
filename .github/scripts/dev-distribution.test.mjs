import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomBytes, randomInt } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import {
  SOURCE_HOSTS,
  SOURCE_NAMES,
  buildManifest,
  channelOf,
  compareVersions,
  githubUrl,
  mirrorUrls,
  nextBeta,
  objectKey,
  optionalMirrors,
  runCommand,
  sourceUrls,
  uploadTargets,
  uploadedMirrors,
  validateManifest,
} from "./dev-distribution.mjs";

const SCRIPT = fileURLToPath(new URL("./dev-distribution.mjs", import.meta.url));
// 版本先后与认通道的共用向量，Rust 侧读的是同一份：各写各的用例可以同时通过，两边的规则却已经分叉
const VERSION_VECTORS = JSON.parse(readFileSync(new URL("../../crates/petalfall-release/testdata/version-order.json", import.meta.url), "utf8"));
const VERSION = `0.${randomInt(0, 50)}.${randomInt(0, 50)}-dev.${randomInt(1, 100_000)}`;
// 运行标识是 <运行号>-<运行次数>。运行号是仓库里递增的大整数；运行次数第一次运行是 1，重跑才往上加，两种都要覆盖到
const RUN_ID = randomInt(1, 2 ** 40);
const RUN_ATTEMPT = randomInt(1, 3) === 1 ? 1 : randomInt(2, 20);
const RUN = `${RUN_ID}-${RUN_ATTEMPT}`;
const FILE_NAME = `Petalfall-Installer-${VERSION}-x64.exe`;
const REPO = "ShinoyukiMiyako/Petalfall";
const TAG = "dev-build";
const KEY = `dev/${VERSION}-${RUN}/${FILE_NAME}`;
const CN = `https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/${KEY}`;
const HK = `https://petalfall-dl.oss-cn-hongkong.aliyuncs.com/${KEY}`;
const GLOBAL = `https://dl.petalfall.org/${KEY}`;
const GITHUB = `https://github.com/${REPO}/releases/download/${TAG}/${FILE_NAME}`;
const SIZE = randomInt(1, 64 * 1024 * 1024);
const SIGNATURE = randomBytes(randomInt(200, 400)).toString("base64");
const ACCOUNT = randomBytes(16).toString("hex");
// beta 分支上的主版本至少为 1；序号 0 是演练用的，同样要认
const BETA_VERSION = `${randomInt(1, 50)}.${randomInt(0, 50)}.${randomInt(0, 50)}-beta.${randomInt(0, 100_000)}`;
const BETA_TAG = `v${BETA_VERSION}`;
const BETA_FILE = `Petalfall-Installer-${BETA_VERSION}-x64.exe`;
const BETA_KEY = `beta/${BETA_VERSION}-${RUN}/${BETA_FILE}`;
const BETA_GITHUB = `https://github.com/${REPO}/releases/download/${BETA_TAG}/${BETA_FILE}`;
const BETA_SOURCES = [
  { name: "cn", url: `https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/${BETA_KEY}` },
  { name: "hk", url: `https://petalfall-dl.oss-cn-hongkong.aliyuncs.com/${BETA_KEY}` },
  { name: "global", url: `https://dl.petalfall.org/${BETA_KEY}` },
  { name: "github", url: BETA_GITHUB },
];
// 正式版的补丁段可以不为 0
const STABLE_VERSION = `${randomInt(1, 50)}.${randomInt(0, 50)}.${randomInt(0, 50)}`;
const STABLE_TAG = `v${STABLE_VERSION}`;
const STABLE_FILE = `Petalfall-Installer-${STABLE_VERSION}-x64.exe`;
const STABLE_KEY = `stable/${STABLE_VERSION}-${RUN}/${STABLE_FILE}`;
const STABLE_GITHUB = `https://github.com/${REPO}/releases/download/${STABLE_TAG}/${STABLE_FILE}`;
const STABLE_SOURCES = [
  { name: "cn", url: `https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/${STABLE_KEY}` },
  { name: "hk", url: `https://petalfall-dl.oss-cn-hongkong.aliyuncs.com/${STABLE_KEY}` },
  { name: "global", url: `https://dl.petalfall.org/${STABLE_KEY}` },
  { name: "github", url: STABLE_GITHUB },
];

const root = mkdtempSync(join(tmpdir(), "dev-distribution-"));
after(() => rmSync(root, { recursive: true, force: true }));

// 三个桶都传上了；dev 上 cn 传不上时清单只列另外两个
const ALL_MIRRORS = ["cn", "hk", "global"];
const WITHOUT_CN = ["hk", "global"];
const expected = { version: VERSION, run: RUN, fileName: FILE_NAME, size: SIZE, repo: REPO, tag: TAG, mirrors: ALL_MIRRORS };
const betaExpected = { ...expected, version: BETA_VERSION, fileName: BETA_FILE, tag: BETA_TAG };
const betaOverrides = { version: BETA_VERSION, fileName: BETA_FILE, tag: BETA_TAG, notes: "修复了启动时的闪退" };

function manifest(overrides = {}) {
  return buildManifest({
    version: VERSION,
    notes: "dev 分支 0123abcd 的自动构建",
    pubDate: new Date().toISOString(),
    signature: SIGNATURE,
    size: SIZE,
    run: RUN,
    fileName: FILE_NAME,
    repo: REPO,
    tag: TAG,
    mirrors: ALL_MIRRORS,
    ...overrides,
  });
}

// upload-to-mirrors.sh 写的上传记录：每行「源名<tab>结果<tab>对象键」
const recordOf = (rows) => rows.map((row) => `${row.join("\t")}\n`).join("");

const entryOf = (m) => m.platforms["windows-x86_64"];
const sourceOf = (m, name) => entryOf(m)["x-sources"].find((source) => source.name === name);

describe("源名与主机", () => {
  it("恰好四个源，顺序是 cn、hk、global、github，各自绑定一个主机", () => {
    assert.deepEqual(SOURCE_NAMES, ["cn", "hk", "global", "github"]);
    assert.deepEqual(SOURCE_HOSTS, {
      cn: "petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com",
      hk: "petalfall-dl.oss-cn-hongkong.aliyuncs.com",
      global: "dl.petalfall.org",
      github: "github.com",
    });
  });
});

// 与香港机 put-manifest 的 VERSION_FORMATS 对齐：dev、beta、stable 三种形状，数字段不带前导零，其余一律认不出
const UNKNOWN_CHANNEL_VERSIONS = [
  "1.0",
  "1.0.0.0",
  "01.0.0",
  "1.0.00",
  "1.0.0+build.5",
  "1.0.0-",
  "1.0.0-rc.1",
  "1.0.0-alpha.1",
  "1.0.0-stable.1",
  "1.0.0-Beta.1",
  "1.0.0-beta",
  "1.0.0-beta.",
  "1.0.0-beta.1.2",
  "1.0.0-beta.1+build.5",
  "1.0.0-beta-1",
  "1.0.0-beta.01",
  "1.0.0-dev.007",
  "01.0.0-beta.1",
  "1.00.0-dev.1",
  "1.0.00-beta.1",
  "1.0-beta.1",
  "１.0.0-dev.1",
  `v${VERSION}`,
  `${VERSION}.1`,
  ` ${VERSION}`,
  "",
];

describe("channelOf", () => {
  it("-dev.N 是 dev，-beta.N 是 beta，没有预发布标识的是 stable，各段为 0 也认", () => {
    assert.equal(channelOf(VERSION), "dev");
    assert.equal(channelOf(BETA_VERSION), "beta");
    assert.equal(channelOf(STABLE_VERSION), "stable");
    assert.equal(channelOf("0.0.0-dev.0"), "dev");
    assert.equal(channelOf("0.0.0-beta.0"), "beta");
    assert.equal(channelOf("10.20.30-beta.9007199254740993"), "beta");
  });

  it("与共用向量的通道条目逐条一致：dev、beta、stable 认得出，null 的认不出、拒绝", () => {
    const checked = new Set();
    for (const { version, channel } of VERSION_VECTORS.channel) {
      if (channel === null) {
        assert.throws(
          () => channelOf(version),
          { message: `认不出版本号的通道：应为 X.Y.Z-dev.N、X.Y.Z-beta.N 或 X.Y.Z，数字段不带前导零：${JSON.stringify(version)}` },
          version,
        );
      } else {
        assert.equal(channelOf(version), channel, version);
      }
      checked.add(String(channel));
    }
    // 向量里缺了哪一类，上面的循环对那一类就是空转
    assert.deepEqual([...checked].sort(), ["beta", "dev", "null", "stable"]);
  });

  it("标识认不出、段数不对、带构建元数据或数字段带前导零时拒绝", () => {
    for (const version of [...UNKNOWN_CHANNEL_VERSIONS, 1, null, undefined]) {
      assert.throws(
        () => channelOf(version),
        { message: `认不出版本号的通道：应为 X.Y.Z-dev.N、X.Y.Z-beta.N 或 X.Y.Z，数字段不带前导零：${JSON.stringify(version)}` },
        String(version),
      );
    }
  });
});

describe("objectKey", () => {
  it("dev 版本是 dev/<版本>-<运行号>-<运行次数>/<文件名>", () => {
    assert.equal(objectKey(VERSION, RUN, FILE_NAME), KEY);
    assert.equal(objectKey(VERSION, "1-1", FILE_NAME), `dev/${VERSION}-1-1/${FILE_NAME}`);
    assert.equal(
      objectKey("0.1.0-dev.38", "19283746501-2", "Petalfall-Installer-0.1.0-dev.38-x64.exe"),
      "dev/0.1.0-dev.38-19283746501-2/Petalfall-Installer-0.1.0-dev.38-x64.exe",
    );
  });

  it("beta 版本是 beta/<版本>-<运行号>-<运行次数>/<文件名>", () => {
    assert.equal(objectKey(BETA_VERSION, RUN, BETA_FILE), BETA_KEY);
    assert.equal(
      objectKey("1.0.0-beta.1", "19283746501-1", "Petalfall-Installer-1.0.0-beta.1-x64.exe"),
      "beta/1.0.0-beta.1-19283746501-1/Petalfall-Installer-1.0.0-beta.1-x64.exe",
    );
  });

  it("正式版是 stable/<版本>-<运行号>-<运行次数>/<文件名>", () => {
    assert.equal(objectKey(STABLE_VERSION, RUN, STABLE_FILE), STABLE_KEY);
    assert.equal(
      objectKey("1.0.0", "19283746501-1", "Petalfall-Installer-1.0.0-x64.exe"),
      "stable/1.0.0-19283746501-1/Petalfall-Installer-1.0.0-x64.exe",
    );
  });

  // 传完包才失败的 beta 运行不建 tag，下一次运行算出同一个版本号、运行次数又是 1，只有运行号不同；
  // 键要是撞上，put-object 写不进 beta/ 下已有的对象，读回的字节也对不上
  it("同一版本、运行次数相同而运行号不同时，键不同；同一运行号的各次重跑也各不相同", () => {
    const later = RUN_ID + randomInt(1, 1000);
    const first = objectKey(BETA_VERSION, `${RUN_ID}-1`, BETA_FILE);
    const second = objectKey(BETA_VERSION, `${later}-1`, BETA_FILE);
    assert.equal(first, `beta/${BETA_VERSION}-${RUN_ID}-1/${BETA_FILE}`);
    assert.equal(second, `beta/${BETA_VERSION}-${later}-1/${BETA_FILE}`);
    assert.notEqual(first, second);
    assert.equal(objectKey(BETA_VERSION, `${RUN_ID}-2`, BETA_FILE), `beta/${BETA_VERSION}-${RUN_ID}-2/${BETA_FILE}`);
    assert.equal(objectKey(VERSION, `${later}-${RUN_ATTEMPT}`, FILE_NAME), `dev/${VERSION}-${later}-${RUN_ATTEMPT}/${FILE_NAME}`);
    assert.notEqual(objectKey(VERSION, `${later}-${RUN_ATTEMPT}`, FILE_NAME), KEY);
  });

  it("版本号认不出通道时拒绝", () => {
    for (const version of UNKNOWN_CHANNEL_VERSIONS) {
      assert.throws(() => objectKey(version, RUN, `x-${version}.exe`), /^Error: 认不出版本号的通道/, version);
    }
  });

  it("运行标识不是两段不带前导零的正整数时拒绝", () => {
    const bad = [
      // 只有一段：工作流照旧只传 $GITHUB_RUN_ATTEMPT，或只传了运行号
      "1",
      String(RUN_ATTEMPT),
      String(RUN_ID),
      // 前导零与 0
      `0${RUN_ID}-1`,
      `${RUN_ID}-01`,
      "0-1",
      "1-0",
      "00-1",
      // 非数字
      "a-1",
      "1-b",
      "1.5-1",
      "1-1.0",
      "0x1F-1",
      "1e3-1",
      "１-1",
      "1-１",
      ` ${RUN}`,
      `${RUN} `,
      `${RUN}\n`,
      "1_1",
      "1+1",
      // 空段
      "",
      "-",
      "-1",
      "1-",
      "1--1",
      // 多一段
      "1-1-1",
      `${RUN}-1`,
      `${VERSION}-${RUN}`,
      // 负号
      "-1-1",
      "1--2",
      "-0-1",
      "+1-1",
      "1-+1",
      // 不是字符串
      1,
      RUN_ID,
      null,
      undefined,
    ];
    for (const run of bad) {
      assert.throws(
        () => objectKey(VERSION, run, FILE_NAME),
        { message: `运行标识应为 <运行号>-<运行次数>（$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT），两段都是不带前导零的正整数：${JSON.stringify(run)}` },
        JSON.stringify(run),
      );
      assert.throws(() => objectKey(BETA_VERSION, run, BETA_FILE), /^Error: 运行标识应为 <运行号>-<运行次数>/, JSON.stringify(run));
    }
  });

  it("文件名带路径分隔、要转义的字符或不含版本号时拒绝", () => {
    for (const fileName of [`a/${FILE_NAME}`, `${FILE_NAME} `, `${FILE_NAME}?x`, "..", ""]) {
      assert.throws(() => objectKey(VERSION, RUN, fileName), /文件名只能由/, fileName);
    }
    assert.throws(() => objectKey(VERSION, RUN, "Petalfall-Installer-x64.exe"), {
      message: `文件名 Petalfall-Installer-x64.exe 里没有版本号 ${VERSION}`,
    });
  });
});

describe("mirrorUrls", () => {
  it("三个桶按 cn、hk、global 给出同一个对象键的公网地址", () => {
    assert.deepEqual(mirrorUrls(KEY), [
      { name: "cn", url: CN },
      { name: "hk", url: HK },
      { name: "global", url: GLOBAL },
    ]);
  });

  it("试跑用的 dev/trial-<运行号>-<运行次数>/ 键同样可用", () => {
    const run = `${randomInt(1, 2 ** 40)}-${randomInt(1, 20)}`;
    assert.equal(mirrorUrls(`dev/trial-${run}/sample-${run}.bin`)[2].url, `https://dl.petalfall.org/dev/trial-${run}/sample-${run}.bin`);
  });

  it("beta/ 下的键给出三个桶上同一个键的地址", () => {
    assert.deepEqual(mirrorUrls(BETA_KEY), BETA_SOURCES.slice(0, 3));
  });

  it("stable/ 下的键给出三个桶上同一个键的地址", () => {
    assert.deepEqual(mirrorUrls(STABLE_KEY), STABLE_SOURCES.slice(0, 3));
  });

  // 前缀是白名单，不是「任意一段」：R2 的凭据能写整个桶，这条校验是它唯一的防线
  it("不在 dev/、beta/ 或 stable/ 下、层数不对、带 .. 或要转义的字符时拒绝", () => {
    const keys = [
      "Stable/a/b",
      "stable/a",
      "release/a/b",
      "Dev/a/b",
      "BETA/a/b",
      "betas/a/b",
      "dev-beta/a/b",
      "constructor/a/b",
      "__proto__/a/b",
      `/${KEY}`,
      `/${BETA_KEY}`,
      "dev/a",
      "beta/a",
      "dev/a/b/c",
      "beta/a/b/c",
      "dev/../b",
      "beta/../b",
      "dev/a/..",
      "beta/./b",
      "dev/a/b c",
      "beta/a/%2e",
      "",
    ];
    for (const key of keys) {
      assert.throws(() => mirrorUrls(key), { message: `对象键应为 <通道>/<目录>/<文件名>，通道只能是 dev、beta、stable：${JSON.stringify(key)}` }, key);
    }
  });
});

describe("uploadTargets", () => {
  it("杭州、香港走 oss 配置段，R2 走 r2 配置段并把账户 ID 拼进端点", () => {
    assert.deepEqual(uploadTargets(ACCOUNT), [
      { name: "cn", profile: "oss", bucket: "petalfall-dl-cn", endpoint: "https://s3.oss-cn-hangzhou.aliyuncs.com", region: "cn-hangzhou" },
      { name: "hk", profile: "oss", bucket: "petalfall-dl", endpoint: "https://s3.oss-cn-hongkong.aliyuncs.com", region: "cn-hongkong" },
      { name: "global", profile: "r2", bucket: "petalfall-dl", endpoint: `https://${ACCOUNT}.r2.cloudflarestorage.com`, region: "auto" },
    ]);
  });

  it("账户 ID 不是 32 位小写十六进制时拒绝，报错里不带原值", () => {
    for (const account of [ACCOUNT.toUpperCase(), ACCOUNT.slice(1), `${ACCOUNT}0`, `${ACCOUNT.slice(0, 31)}g`, ""]) {
      assert.throws(
        () => uploadTargets(account),
        (err) => err.message === `R2 账户 ID 应为 32 位小写十六进制，实际长度 ${account.length}`,
        account,
      );
    }
  });

  const CN_TARGET = { name: "cn", profile: "oss", bucket: "petalfall-dl-cn", endpoint: "https://s3.oss-cn-hangzhou.aliyuncs.com", region: "cn-hangzhou" };

  // 国内的自托管机只传 cn，它的环境里没有 R2 账户 ID，也不该为了拿到上传目标去要
  it("点名只要 cn 时不要账户 ID，只返回 cn 这一个目标", () => {
    assert.deepEqual(uploadTargets(undefined, ["cn"]), [CN_TARGET]);
    assert.deepEqual(uploadTargets(ACCOUNT, ["cn"]), [CN_TARGET]);
  });

  it("点了几个就按表里的先后返回几个，与点名的先后无关", () => {
    assert.deepEqual(
      uploadTargets(ACCOUNT, ["global", "cn"]).map(({ name, endpoint }) => [name, endpoint]),
      [
        ["cn", "https://s3.oss-cn-hangzhou.aliyuncs.com"],
        ["global", `https://${ACCOUNT}.r2.cloudflarestorage.com`],
      ],
    );
    assert.deepEqual(uploadTargets(undefined, ["hk", "cn"]).map(({ name }) => name), ["cn", "hk"]);
  });

  it("点名里有 R2 的桶却没给账户 ID 时拒绝；给了就照样查格式，用不上也不放过", () => {
    for (const names of [["global"], ["cn", "global"], undefined]) {
      assert.throws(() => uploadTargets(undefined, names), { message: "要处理的桶里有 R2 的 global，必须给 R2 账户 ID" }, String(names));
    }
    assert.throws(() => uploadTargets(ACCOUNT.toUpperCase(), ["cn"]), { message: `R2 账户 ID 应为 32 位小写十六进制，实际长度 ${ACCOUNT.length}` });
  });

  it("点名为空、不是数组、有认不出的名字或重复时拒绝；github 不是桶", () => {
    for (const names of [[], "cn", null]) {
      assert.throws(() => uploadTargets(ACCOUNT, names), /^Error: 要处理的桶应是非空数组/, JSON.stringify(names));
    }
    for (const name of ["github", "CN", "", "constructor"]) {
      assert.throws(() => uploadTargets(ACCOUNT, ["cn", name]), { message: `桶名 ${JSON.stringify(name)} 不在 cn、hk、global 之列` }, name);
    }
    assert.throws(() => uploadTargets(undefined, ["cn", "hk", "cn"]), { message: "桶 cn 重复" });
  });
});

describe("githubUrl 与 sourceUrls", () => {
  it("github 源指向滚动预发布下同名的资产", () => {
    assert.equal(githubUrl(REPO, TAG, FILE_NAME), GITHUB);
    assert.throws(() => githubUrl("ShinoyukiMiyako", TAG, FILE_NAME), /仓库应为 owner\/name/);
    assert.throws(() => githubUrl(`${REPO}/x`, TAG, FILE_NAME), /仓库应为 owner\/name/);
  });

  const devSources = (mirrors) => sourceUrls({ version: VERSION, run: RUN, fileName: FILE_NAME, repo: REPO, tag: TAG, mirrors });
  const betaSources = (mirrors) => sourceUrls({ version: BETA_VERSION, run: RUN, fileName: BETA_FILE, repo: REPO, tag: BETA_TAG, mirrors });

  it("三个桶都传上时四个源依次是 cn、hk、global、github", () => {
    assert.deepEqual(devSources(ALL_MIRRORS), [
      { name: "cn", url: CN },
      { name: "hk", url: HK },
      { name: "global", url: GLOBAL },
      { name: "github", url: GITHUB },
    ]);
  });

  it("dev 上 cn 没传上时只列 hk、global、github，按桶表的先后，与传进来的先后无关", () => {
    const expectedSources = [
      { name: "hk", url: HK },
      { name: "global", url: GLOBAL },
      { name: "github", url: GITHUB },
    ];
    assert.deepEqual(devSources(WITHOUT_CN), expectedSources);
    assert.deepEqual(devSources(["global", "hk"]), expectedSources);
    assert.deepEqual(devSources(["global", "cn", "hk"]).map(({ name }) => name), ["cn", "hk", "global", "github"]);
  });

  it("dev 上 hk 或 global 没传上时拒绝：只有 cn 可以缺", () => {
    for (const [mirrors, missing] of [
      [["cn", "global"], "hk"],
      [["cn", "hk"], "global"],
      [["global"], "hk"],
      [["cn"], "hk、global"],
      [[], "hk、global"],
    ]) {
      assert.throws(() => devSources(mirrors), { message: `dev 通道上 ${missing} 不许缺，没有传上就不能发版` }, mirrors.join(","));
    }
  });

  it("beta 的桶源在 beta/ 下，github 源指向这一版自己的 Release v<版本>", () => {
    assert.deepEqual(betaSources(ALL_MIRRORS), BETA_SOURCES);
  });

  it("beta 上哪个桶没传上都拒绝，cn 也一样", () => {
    for (const [mirrors, missing] of [
      [WITHOUT_CN, "cn"],
      [["cn", "global"], "hk"],
      [["cn", "hk"], "global"],
      [[], "cn、hk、global"],
    ]) {
      assert.throws(() => betaSources(mirrors), { message: `beta 通道上 ${missing} 不许缺，没有传上就不能发版` }, mirrors.join(","));
    }
  });

  it("传上的桶不是数组、有认不出的名字或重复时拒绝；github 不是桶，也不能写进去", () => {
    for (const mirrors of [undefined, null, "cn,hk,global", { cn: true }]) {
      assert.throws(() => devSources(mirrors), /^Error: 传上的桶应是数组/, String(mirrors));
    }
    for (const name of ["github", "CN", "cdn", "", "constructor"]) {
      assert.throws(() => devSources([...ALL_MIRRORS, name]), { message: `桶名 ${JSON.stringify(name)} 不在 cn、hk、global 之列` }, name);
    }
    assert.throws(() => devSources(["hk", "global", "hk"]), { message: "桶 hk 重复" });
  });

  it("beta 的 tag 不是 v<版本> 时拒绝：滚动预发布或别的版本的附件会被删、会对不上", () => {
    const other = BETA_VERSION.replace(/\d+$/, (n) => String(Number(n) + 1));
    for (const tag of [TAG, BETA_VERSION, `v${other}`, `V${BETA_VERSION}`, `${BETA_TAG}-1`]) {
      assert.throws(
        () => sourceUrls({ version: BETA_VERSION, run: RUN, fileName: BETA_FILE, repo: REPO, tag, mirrors: ALL_MIRRORS }),
        { message: `beta 版本 ${BETA_VERSION} 的 tag 应为 ${BETA_TAG}，实际 ${JSON.stringify(tag)}` },
        tag,
      );
    }
  });
});

describe("buildManifest", () => {
  it("插件的标准格式加 x-size 与 x-sources，url 等于不会过期的 github 源", () => {
    const pubDate = new Date(randomInt(1_700_000_000, 2_000_000_000) * 1000).toISOString();
    const built = buildManifest({
      version: VERSION,
      notes: "说明",
      pubDate,
      signature: SIGNATURE,
      size: SIZE,
      run: RUN,
      fileName: FILE_NAME,
      repo: REPO,
      tag: TAG,
      mirrors: ALL_MIRRORS,
    });
    assert.deepEqual(built, {
      version: VERSION,
      notes: "说明",
      pub_date: pubDate,
      platforms: {
        "windows-x86_64": {
          signature: SIGNATURE,
          url: GITHUB,
          "x-size": SIZE,
          "x-sources": [
            { name: "cn", url: CN },
            { name: "hk", url: HK },
            { name: "global", url: GLOBAL },
            { name: "github", url: GITHUB },
          ],
        },
      },
    });
  });

  it("beta 清单的桶源在 beta/ 下，url 等于这一版 Release 的附件", () => {
    const built = manifest(betaOverrides);
    assert.equal(built.version, BETA_VERSION);
    assert.equal(built.notes, "修复了启动时的闪退");
    assert.equal(entryOf(built).url, BETA_GITHUB);
    assert.deepEqual(entryOf(built)["x-sources"], BETA_SOURCES);
  });

  it("dev 上 cn 没传上时 x-sources 不列 cn，url 照样是 github 源", () => {
    const built = manifest({ mirrors: WITHOUT_CN });
    assert.deepEqual(entryOf(built)["x-sources"], [
      { name: "hk", url: HK },
      { name: "global", url: GLOBAL },
      { name: "github", url: GITHUB },
    ]);
    assert.equal(entryOf(built).url, GITHUB);
  });

  it("beta 上 cn 没传上时不生成清单", () => {
    assert.throws(() => manifest({ ...betaOverrides, mirrors: WITHOUT_CN }), { message: "beta 通道上 cn 不许缺，没有传上就不能发版" });
  });
});

describe("optionalMirrors", () => {
  it("dev 只有 cn 可以缺，beta 与 stable 一个都不能缺", () => {
    assert.deepEqual(optionalMirrors("dev"), ["cn"]);
    assert.deepEqual(optionalMirrors("beta"), []);
    assert.deepEqual(optionalMirrors("stable"), []);
  });

  it("别的通道名一律拒绝，原型链上的名字也不认", () => {
    for (const channel of ["Stable", "Dev", "", "constructor", "__proto__", "toString", undefined]) {
      assert.throws(() => optionalMirrors(channel), { message: `通道 ${JSON.stringify(channel)} 没有定义哪些桶可以缺` }, String(channel));
    }
  });
});

describe("uploadedMirrors", () => {
  const OTHER_KEY = `dev/${VERSION}-${RUN}/Petalfall_${VERSION}_x64-setup.exe`;

  it("返回这个键上记为 ok 的桶，按桶表的先后；别的键上的行不管结果", () => {
    const record = recordOf([
      ["global", "ok", KEY],
      ["cn", "failed", KEY],
      ["cn", "failed", OTHER_KEY],
      ["hk", "ok", KEY],
      ["hk", "ok", OTHER_KEY],
      ["global", "ok", OTHER_KEY],
    ]);
    assert.deepEqual(uploadedMirrors(record, KEY), WITHOUT_CN);
    assert.deepEqual(uploadedMirrors(record, OTHER_KEY), WITHOUT_CN);
    assert.deepEqual(uploadedMirrors(recordOf(ALL_MIRRORS.map((name) => [name, "ok", BETA_KEY])), BETA_KEY), ALL_MIRRORS);
  });

  it("引导程序传上了 cn、NSIS 包没传上时，引导程序的键上照样有 cn：清单只管引导程序", () => {
    const record = recordOf([
      ...ALL_MIRRORS.map((name) => [name, "ok", KEY]),
      ["cn", "failed", OTHER_KEY],
      ["hk", "ok", OTHER_KEY],
      ["global", "ok", OTHER_KEY],
    ]);
    assert.deepEqual(uploadedMirrors(record, KEY), ALL_MIRRORS);
  });

  it("这个键上少了哪个桶的结果就拒绝：没走完上传的桶不能当成传上，也不能当成可以不管", () => {
    for (const absent of ALL_MIRRORS) {
      const record = recordOf(ALL_MIRRORS.filter((name) => name !== absent).map((name) => [name, "ok", KEY]));
      assert.throws(() => uploadedMirrors(record, KEY), { message: `上传记录里没有 ${absent} 传 ${KEY} 的结果` }, absent);
    }
    assert.throws(() => uploadedMirrors("", KEY), { message: `上传记录里没有 cn、hk、global 传 ${KEY} 的结果` });
    // 只有别的键的记录：工作流把 NSIS 包的键当成了引导程序的
    assert.throws(() => uploadedMirrors(recordOf(ALL_MIRRORS.map((name) => [name, "ok", OTHER_KEY])), KEY), /^Error: 上传记录里没有 cn、hk、global 传 /);
  });

  it("同一个桶在这个键上不止一行时拒绝，哪怕结果相同", () => {
    for (const second of ["ok", "failed"]) {
      const record = recordOf([...ALL_MIRRORS.map((name) => [name, "ok", KEY]), ["hk", second, KEY]]);
      assert.throws(() => uploadedMirrors(record, KEY), { message: `上传记录里 hk 传 ${KEY} 的结果不止一行` }, second);
    }
  });

  it("有一行认不出就拒绝，哪怕它是别的键的：字段数、源名、结果都按确切的写法", () => {
    const good = ALL_MIRRORS.map((name) => [name, "ok", KEY]);
    for (const bad of [
      "cn ok " + KEY,
      `cn\tok`,
      `cn\tok\t${KEY}\textra`,
      `github\tok\t${KEY}`,
      `CN\tok\t${OTHER_KEY}`,
      `cn\tOK\t${OTHER_KEY}`,
      `cn\tskipped\t${OTHER_KEY}`,
      `cn\t\t${OTHER_KEY}`,
      "",
    ]) {
      const record = `${recordOf(good)}${bad}\n`;
      assert.throws(() => uploadedMirrors(record, KEY), { message: `上传记录第 4 行应为「源名<tab>ok|failed<tab>对象键」：${JSON.stringify(bad)}` }, bad);
    }
  });

  it("行里的对象键不合法、带 CR 时拒绝；要查的键不合法时也拒绝", () => {
    for (const recordKey of [`release/${VERSION}-${RUN}/${FILE_NAME}`, `${KEY}\r`, "dev/a", ""]) {
      const record = recordOf([...ALL_MIRRORS.map((name) => [name, "ok", KEY]), ["cn", "ok", recordKey]]);
      assert.throws(() => uploadedMirrors(record, KEY), /^Error: 对象键应为 <通道>\/<目录>\/<文件名>/, JSON.stringify(recordKey));
    }
    assert.throws(() => uploadedMirrors(recordOf(ALL_MIRRORS.map((name) => [name, "ok", KEY])), `/${KEY}`), /^Error: 对象键应为 /);
    assert.throws(() => uploadedMirrors(Buffer.from(""), KEY), { message: "上传记录应是文件内容的文本" });
  });

  it("随机打乱的记录里照样只取这个键上记为 ok 的", () => {
    const results = Object.fromEntries(ALL_MIRRORS.map((name) => [name, randomInt(0, 2) === 0 ? "ok" : "failed"]));
    const rows = [
      ...ALL_MIRRORS.map((name) => [name, results[name], KEY]),
      ...ALL_MIRRORS.map((name) => [name, randomInt(0, 2) === 0 ? "ok" : "failed", OTHER_KEY]),
    ];
    for (let i = rows.length - 1; i > 0; i--) {
      const j = randomInt(0, i + 1);
      [rows[i], rows[j]] = [rows[j], rows[i]];
    }
    assert.deepEqual(
      uploadedMirrors(recordOf(rows), KEY),
      ALL_MIRRORS.filter((name) => results[name] === "ok"),
    );
  });
});

describe("validateManifest", () => {
  it("生成的清单经 JSON 往返后通过", () => {
    assert.equal(validateManifest(JSON.parse(JSON.stringify(manifest())), expected), undefined);
  });

  it("生成的 beta 清单经 JSON 往返后通过", () => {
    assert.equal(validateManifest(JSON.parse(JSON.stringify(manifest(betaOverrides))), betaExpected), undefined);
  });

  it("dev 清单拿 beta 的期望比时拒绝，反过来也拒绝：版本、前缀和 tag 都跟着通道走", () => {
    assert.throws(() => validateManifest(manifest(), betaExpected), /^Error: 清单的 version 是 /);
    assert.throws(() => validateManifest(manifest(betaOverrides), expected), /^Error: 清单的 version 是 /);
    // 只把三个桶源的前缀换成 dev/，其余与合法的 beta 清单相同：只靠前缀拦下
    const m = manifest(betaOverrides);
    for (const source of entryOf(m)["x-sources"].slice(0, 3)) source.url = source.url.replace("/beta/", "/dev/");
    assert.throws(() => validateManifest(m, betaExpected), {
      message: `源 cn 的路径是 /dev/${BETA_VERSION}-${RUN}/${BETA_FILE}，应为 /${BETA_KEY}`,
    });
  });

  it("beta 清单的 tag 不是 v<版本> 时拒绝，哪怕 github 源与传进来的 tag 一致", () => {
    const m = manifest({ ...betaOverrides, tag: BETA_TAG });
    const wrong = TAG;
    entryOf(m)["x-sources"][3].url = BETA_GITHUB.replace(`/${BETA_TAG}/`, `/${wrong}/`);
    entryOf(m).url = entryOf(m)["x-sources"][3].url;
    assert.throws(() => validateManifest(m, { ...betaExpected, tag: wrong }), {
      message: `beta 版本 ${BETA_VERSION} 的 tag 应为 ${BETA_TAG}，实际 ${JSON.stringify(wrong)}`,
    });
  });

  // 上限与 put-manifest 一致，按 Unicode 码位数：增补平面的字符在 JS 里占两个 UTF-16 单元，按 length 数会在 2000 个时就误拒
  it("notes 恰好 4000 个码位时通过，哪怕全是增补平面的字符；再多一个就拒绝", () => {
    const clef = "\u{1D11E}";
    for (const notes of ["说".repeat(4000), clef.repeat(4000), `${"a".repeat(3999)}${clef}`]) {
      assert.equal(validateManifest(manifest({ ...betaOverrides, notes }), betaExpected), undefined, notes.length);
    }
    for (const notes of ["说".repeat(4001), clef.repeat(4001), `${clef.repeat(4000)}a`, "a".repeat(4000 + randomInt(1, 4000))]) {
      const chars = [...notes].length;
      assert.throws(
        () => validateManifest(manifest({ ...betaOverrides, notes }), betaExpected),
        { message: `清单的 notes 有 ${chars} 个字符，超过 4000` },
        String(chars),
      );
    }
  });

  it("notes 含孤立的 UTF-16 代理项时拒绝：put-manifest 拒收，插件解析清单时会报错", () => {
    for (const notes of ["修复\uD800", "\uDD1E修复", "a\uDBFFb", "\uDC00\uD800"]) {
      assert.throws(() => validateManifest(manifest({ ...betaOverrides, notes }), betaExpected), {
        message: "清单的 notes 含孤立的 UTF-16 代理项，插件解析清单时会报错",
      });
    }
  });

  it("x-sources 换了顺序照样通过：客户端按自己的规范顺序排，不看清单里的顺序", () => {
    const m = manifest();
    entryOf(m)["x-sources"].reverse();
    assert.equal(validateManifest(m, expected), undefined);
  });

  it("dev 上 cn 没传上时，不列 cn 的清单拿同一份传上的桶比，经 JSON 往返后通过", () => {
    const m = JSON.parse(JSON.stringify(manifest({ mirrors: WITHOUT_CN })));
    assert.equal(validateManifest(m, { ...expected, mirrors: WITHOUT_CN }), undefined);
  });

  it("清单列了这次没传上的桶时拒绝：它没从公网核对过字节，客户端会先去试一个可能 404 的地址", () => {
    assert.throws(() => validateManifest(manifest(), { ...expected, mirrors: WITHOUT_CN }), {
      message: "x-sources 列了这次没有传上的源 cn",
    });
  });

  it("传上了的桶清单里却没有时拒绝：缺的是哪个就报哪个", () => {
    assert.throws(() => validateManifest(manifest({ mirrors: WITHOUT_CN }), expected), { message: "x-sources 缺源 cn" });
    const m = manifest({ mirrors: WITHOUT_CN });
    entryOf(m)["x-sources"].splice(0, 1);
    assert.throws(() => validateManifest(m, { ...expected, mirrors: WITHOUT_CN }), { message: "x-sources 缺源 hk" });
  });

  it("桶缺了也必须有 github 源：它是 url 指向的那一个，旧客户端只认它", () => {
    const m = manifest({ mirrors: WITHOUT_CN });
    entryOf(m)["x-sources"].pop();
    assert.throws(() => validateManifest(m, { ...expected, mirrors: WITHOUT_CN }), { message: "x-sources 缺源 github" });
  });

  it("期望的桶不合本通道的规矩时拒绝，哪怕清单与它一致：beta 不许缺 cn，dev 不许缺 hk", () => {
    const beta = manifest(betaOverrides);
    entryOf(beta)["x-sources"].splice(0, 1);
    assert.throws(() => validateManifest(beta, { ...betaExpected, mirrors: WITHOUT_CN }), {
      message: "beta 通道上 cn 不许缺，没有传上就不能发版",
    });
    const dev = manifest();
    entryOf(dev)["x-sources"].splice(1, 1);
    assert.throws(() => validateManifest(dev, { ...expected, mirrors: ["cn", "global"] }), {
      message: "dev 通道上 hk 不许缺，没有传上就不能发版",
    });
  });

  it("pub_date 是 toISOString 形状的真实时刻时通过：闰年的 2 月 29 日、一年最后一毫秒、随机时刻", () => {
    const random = new Date(randomInt(Date.UTC(2000, 0, 1), Date.UTC(2100, 0, 1))).toISOString();
    for (const pubDate of ["2028-02-29T00:00:00.000Z", "2026-12-31T23:59:59.999Z", "2026-01-01T00:00:00.000Z", random]) {
      assert.equal(validateManifest(manifest({ pubDate }), expected), undefined, pubDate);
    }
  });

  // 与客户端、put-manifest 共用的上限写成字面量：哪一处单独改了常量，这里会挂
  it("x-size 恰好 268435456 字节时通过，再多 1 字节就拒绝，哪怕引导程序确实这么大", () => {
    const limit = 268435456;
    assert.equal(validateManifest(manifest({ size: limit }), { ...expected, size: limit }), undefined);
    for (const size of [limit + 1, limit + randomInt(2, 2 ** 40), Number.MAX_SAFE_INTEGER]) {
      assert.throws(
        () => validateManifest(manifest({ size }), { ...expected, size }),
        { message: `x-size 是 ${size}，超过更新包上限 ${limit} 字节` },
        String(size),
      );
    }
  });

  it("拒绝：清单不是对象", () => {
    for (const value of [null, [], "{}"]) {
      assert.throws(() => validateManifest(value, expected), { message: "清单应是对象" }, JSON.stringify(value));
    }
  });

  // 同一运行的下一次重跑，与运行号不同、运行次数相同的另一次运行（失败的 beta 运行之后，下一次运行就是这样）
  const rerun = `${RUN_ID}-${RUN_ATTEMPT + 1}`;
  const nextRun = `${RUN_ID + randomInt(1, 1000)}-${RUN_ATTEMPT}`;
  const moved = (url, run) => url.replace(`/${VERSION}-${RUN}/`, `/${VERSION}-${run}/`);
  const other = (url) => moved(url, rerun);
  // 每条只改一处，其余保持合法，确认拦下它的就是对应那条规则
  const cases = [
    ["顶层多一个键", (m) => Object.assign(m, { "x-note": "" }), /^清单的键应为 /],
    ["version 和期望不同", (m) => Object.assign(m, { version: VERSION.replace(/\d+$/, (n) => String(Number(n) + 1)) }), /^清单的 version 是 /],
    ["notes 为空", (m) => Object.assign(m, { notes: "" }), /^清单的 notes 应是非空字符串$/],
    ["pub_date 不是 RFC 3339", (m) => Object.assign(m, { pub_date: "2026-11-04 12:00:00" }), /^清单的 pub_date 应是真实存在的 UTC 时刻/],
    ["pub_date 的月和日都越界", (m) => Object.assign(m, { pub_date: "2026-13-40T00:00:00Z" }), /^清单的 pub_date 应是真实存在的 UTC 时刻/],
    // 下面四个 Date.parse 都不报 NaN，会滚到下一天；插件解析时拒收，整份清单作废。只坏日期一处，形状与 build 写出的一致
    ...["2026-02-30T00:00:00.000Z", "2026-02-29T00:00:00.000Z", "2026-04-31T00:00:00.000Z", "2026-11-04T24:00:00.000Z"].map((pubDate) => [
      `pub_date 是不存在的时刻 ${pubDate}`,
      (m) => Object.assign(m, { pub_date: pubDate }),
      new RegExp(`^清单的 pub_date 应是真实存在的 UTC 时刻，形如 YYYY-MM-DDTHH:mm:ss\\.sssZ："${pubDate.replaceAll(".", "\\.")}"$`),
    ]),
    ["pub_date 合乎 RFC 3339 但不是 build 写出的形状", (m) => Object.assign(m, { pub_date: "2026-11-04T12:00:00Z" }), /^清单的 pub_date 应是真实存在的 UTC 时刻/],
    ["多一个平台", (m) => Object.assign(m.platforms, { "darwin-aarch64": entryOf(m) }), /^platforms的键应为 windows-x86_64/],
    ["平台条目缺 x-size", (m) => delete entryOf(m)["x-size"], /^windows-x86_64的键应为 /],
    ["平台条目的扩展字段拼错", (m) => Object.assign(entryOf(m), { "x-source": entryOf(m)["x-sources"] }), /^windows-x86_64的键应为 /],
    ["signature 为空", (m) => Object.assign(entryOf(m), { signature: "" }), /^signature 应是非空的 base64 字符串$/],
    ["signature 不是 base64", (m) => Object.assign(entryOf(m), { signature: "abc def" }), /^signature 应是非空的 base64 字符串$/],
    ["x-size 是字符串", (m) => Object.assign(entryOf(m), { "x-size": String(SIZE) }), /^x-size 应是正整数/],
    ["x-size 为 0", (m) => Object.assign(entryOf(m), { "x-size": 0 }), /^x-size 应是正整数/],
    ["x-size 和引导程序不符", (m) => Object.assign(entryOf(m), { "x-size": SIZE + 1 }), new RegExp(`^x-size 是 ${SIZE + 1}，引导程序实际 ${SIZE} 字节$`)],
    ["x-sources 不是数组", (m) => Object.assign(entryOf(m), { "x-sources": { cn: CN } }), /^x-sources 应是数组$/],
    ["x-sources 为空", (m) => Object.assign(entryOf(m), { "x-sources": [] }), /^x-sources 缺源 cn、hk、global、github$/],
    ["缺 github 源", (m) => entryOf(m)["x-sources"].pop(), /^x-sources 缺源 github$/],
    ["源重复", (m) => entryOf(m)["x-sources"].splice(3, 1, { name: "hk", url: HK }), /^源 hk 重复$/],
    ["源名不在四个之列", (m) => Object.assign(sourceOf(m, "global"), { name: "cdn" }), /^源名 "cdn" 不在 cn、hk、global、github 之列$/],
    ["源条目多一个键", (m) => Object.assign(entryOf(m)["x-sources"][0], { weight: 1 }), /^x-sources 第 1 条的键应为 /],
    ["源的 url 不是字符串", (m) => Object.assign(sourceOf(m, "hk"), { url: null }), /^源 hk 的 url 应是字符串$/],
    ["源的 url 不是合法 URL", (m) => Object.assign(sourceOf(m, "hk"), { url: "not a url" }), /^源 hk 的地址不是合法 URL/],
    ["源是 http", (m) => Object.assign(sourceOf(m, "global"), { url: GLOBAL.replace("https:", "http:") }), /^源 global 的地址必须是 https/],
    ["cn 用了香港的主机", (m) => Object.assign(sourceOf(m, "cn"), { url: HK }), /^源 cn 的主机是 petalfall-dl\.oss-cn-hongkong\.aliyuncs\.com，应为 petalfall-dl-cn\.oss-cn-hangzhou\.aliyuncs\.com$/],
    ["主机不在白名单", (m) => Object.assign(sourceOf(m, "global"), { url: `https://evil.example/${KEY}` }), /^源 global 的主机是 evil\.example，应为 dl\.petalfall\.org$/],
    ["带端口", (m) => Object.assign(sourceOf(m, "global"), { url: `https://dl.petalfall.org:8443/${KEY}` }), /^源 global 的地址不能带端口、用户信息、查询串或片段/],
    ["带用户信息", (m) => Object.assign(sourceOf(m, "global"), { url: `https://u:p@dl.petalfall.org/${KEY}` }), /^源 global 的地址不能带端口、用户信息、查询串或片段/],
    ["带查询串", (m) => Object.assign(sourceOf(m, "github"), { url: `${GITHUB}?x=1` }), /^源 github 的地址不能带端口、用户信息、查询串或片段/],
    ["写了默认端口 443", (m) => Object.assign(sourceOf(m, "global"), { url: `https://dl.petalfall.org:443/${KEY}` }), /^源 global 的地址不是规范形式/],
    ["主机大写", (m) => Object.assign(sourceOf(m, "global"), { url: `https://DL.petalfall.org/${KEY}` }), /^源 global 的地址不是规范形式/],
    ["桶里的路径不带版本", (m) => Object.assign(sourceOf(m, "hk"), { url: `https://petalfall-dl.oss-cn-hongkong.aliyuncs.com/dev/latest/${FILE_NAME}` }), /^源 hk 的路径是 \/dev\/latest\//],
    ["三个桶的路径不是同一次运行", (m) => Object.assign(sourceOf(m, "global"), { url: other(GLOBAL) }), /^源 global 的路径是 /],
    [
      "桶的路径是运行次数相同、运行号不同的另一次运行",
      (m) => Object.assign(sourceOf(m, "hk"), { url: moved(HK, nextRun) }),
      `源 hk 的路径是 /dev/${VERSION}-${nextRun}/${FILE_NAME}，应为 /${KEY}`,
    ],
    ["github 源指向别的 tag", (m) => Object.assign(sourceOf(m, "github"), { url: GITHUB.replace(`/${TAG}/`, "/dev/") }), /^源 github 的路径是 /],
    ["url 不在 x-sources 里", (m) => Object.assign(entryOf(m), { url: other(CN) }), /^url 不在 x-sources 里/],
    // cn 是改指 github 之前的取法：桶里的对象 30 天后过期，dev 停更久了旧客户端会一直 404
    ...[["cn", CN], ["hk", HK], ["global", GLOBAL]].map(([name, url]) => [
      `url 是 x-sources 里的 ${name} 源`,
      (m) => Object.assign(entryOf(m), { url }),
      new RegExp(`^url 应等于 github 源 ${GITHUB.replaceAll(".", "\\.")}，实际 ${url.replaceAll(".", "\\.")}$`),
    ]),
  ];

  for (const [title, mutate, message] of cases) {
    it(`拒绝：${title}`, () => {
      const m = manifest();
      mutate(m);
      assert.throws(() => validateManifest(m, expected), { message });
    });
  }
});

describe("compareVersions", () => {
  // 本项目三个通道的先后（同一基础号下 beta 低于 dev，dev 低于正式版；抬基础号；序号按数值比）都在共用向量里
  it("与共用向量的先后条目逐条一致，两个参数对调时结果取反", () => {
    const checked = new Set();
    for (const { a, b, cmp } of VERSION_VECTORS.order) {
      assert.equal(compareVersions(a, b), cmp, `${a} 对 ${b}`);
      assert.equal(compareVersions(b, a), cmp === 0 ? 0 : -cmp, `${b} 对 ${a}`);
      checked.add(cmp);
    }
    // 向量里缺了哪一种结果，上面的循环对那一种就是空转
    assert.deepEqual([...checked].sort((x, y) => x - y), [-1, 0, 1]);
  });

  // 下面是向量只放标准形状、覆盖不到的写法。每条链从小到大排好，任取两项比出的都应是它们在链里的先后
  const chains = [
    // semver 2.0 第 11 条给的例子
    ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0"],
    // 纯数字段低于含字母的段（0a 含字母，按 ASCII 比）；ASCII 里大写字母排在小写前面；段多的更高
    ["1.0.0-1", "1.0.0-99", "1.0.0-0a", "1.0.0-B", "1.0.0-a", "1.0.0-a.1", "1.0.0-a.1.0", "1.0.0-a-b"],
  ];

  for (const chain of chains) {
    it(`按 semver 优先级排序：${chain[0]} 到 ${chain.at(-1)}`, () => {
      for (const [i, a] of chain.entries()) {
        for (const [j, b] of chain.entries()) {
          assert.equal(compareVersions(a, b), Math.sign(i - j), `${a} 对 ${b}`);
        }
      }
    });
  }

  it("预发布序号按数值比，不按字符串比", () => {
    for (let round = 0; round < 50; round++) {
      const n = randomInt(0, 1_000_000);
      const m = randomInt(0, 1_000_000);
      assert.equal(compareVersions(`1.0.0-beta.${n}`, `1.0.0-beta.${m}`), Math.sign(n - m), `${n} 对 ${m}`);
      assert.equal(compareVersions(`${n}.0.0`, `${m}.0.0`), Math.sign(n - m), `${n} 对 ${m}`);
    }
  });

  // 2^53 + 1 换成 Number 会舍入成 2^53，两边就成了相等
  it("超过 2^53 的数字段照样比得出先后", () => {
    assert.equal(compareVersions("9007199254740993.0.0", "9007199254740992.0.0"), 1);
  });

  it("构建元数据不参与比较", () => {
    assert.equal(compareVersions("1.0.0+a", "1.0.0+b.1"), 0);
    assert.equal(compareVersions("1.0.0-beta.1+x", "1.0.0-beta.1"), 0);
    assert.equal(compareVersions("1.0.0-01a", "1.0.0-01a"), 0);
  });

  it("不是 semver 版本号时拒绝，两个参数哪个不合法都一样", () => {
    for (const bad of ["v1.0.0", "1.0", "1", "01.0.0", "1.01.0", "1.0.00", "1.0.0-", "1.0.0-beta..1", "1.0.0-beta.", "1.0.0+", "1.0.0-β", " 1.0.0", "1.0.0 ", "", null]) {
      const message = `不是 semver 版本号：${JSON.stringify(bad)}`;
      assert.throws(() => compareVersions(bad, "1.0.0"), { message }, String(bad));
      assert.throws(() => compareVersions("1.0.0", bad), { message }, String(bad));
    }
  });

  it("预发布里的纯数字段带前导零时拒绝", () => {
    for (const bad of ["1.0.0-beta.01", "1.0.0-00", "1.0.0-dev.007+x"]) {
      assert.throws(() => compareVersions(bad, "1.0.0"), { message: `${JSON.stringify(bad)} 的预发布段有前导零` }, bad);
    }
  });
});

describe("nextBeta", () => {
  it("只认 v<基础号>-beta.<N>，取最大的 N 加 1", () => {
    const tags = [
      "dev-build",
      "v1.0.0-beta.1",
      "v1.0.0-beta.3",
      "v1.0.0-beta.10",
      "v1.0.0-beta.2",
      // 别的基础号、正式版、别的标识、不带 v、多一段、前导零、点没转义就会误认的形状，都不算
      "v1.0.1-beta.20",
      "v11.0.0-beta.30",
      "v1.0.0",
      "v1.0.0-dev.40",
      "1.0.0-beta.50",
      "v1.0.0-beta.60.1",
      "v1.0.0-beta.70-x",
      "v1.0.0-beta.080",
      "v1a0a0-beta.90",
      "xv1.0.0-beta.100",
      "v1.0.0-beta.",
      "",
    ];
    assert.equal(nextBeta("1.0.0", tags), "11");
  });

  it("一个都没有时是 1；只有 beta.0 时也是 1", () => {
    assert.equal(nextBeta("1.0.0", []), "1");
    assert.equal(nextBeta("1.0.0", ["", "dev-build", "v1.0.0"]), "1");
    assert.equal(nextBeta("2.3.0", ["v2.3.0-beta.0"]), "1");
  });

  it("随机的基础号和序号，顺序打乱，混着只差一个字符就会被误认的行", () => {
    const base = `${randomInt(1, 100)}.${randomInt(0, 100)}.0`;
    const numbers = Array.from({ length: randomInt(1, 30) }, () => randomInt(0, 100_000));
    const noise = numbers.map((n) => `v${base}-beta.${n + 100_000}x`);
    const tags = [...numbers.map((n) => `v${base}-beta.${n}`), ...noise];
    for (let i = tags.length - 1; i > 0; i--) {
      const j = randomInt(0, i + 1);
      [tags[i], tags[j]] = [tags[j], tags[i]];
    }
    assert.equal(nextBeta(base, tags), String(Math.max(...numbers) + 1));
  });

  it("超过 2^53 的序号照样加 1", () => {
    assert.equal(nextBeta("1.0.0", ["v1.0.0-beta.9007199254740993"]), "9007199254740994");
  });

  it("基础号不是 X.Y.Z 时拒绝", () => {
    for (const base of ["1.0", "1.0.0.0", "v1.0.0", "1.0.0-beta.1", "01.0.0", "1.00.0", "1.0.0 ", "", null]) {
      assert.throws(() => nextBeta(base, []), { message: `基础号应为 X.Y.Z，数字段不带前导零：${JSON.stringify(base)}` }, String(base));
    }
  });

  // dev 已在 1.0.0 及以上，0.x 的 beta 版本低于所有现行的 dev 版本
  it("基础号的主版本小于 1 时拒绝", () => {
    for (const base of ["0.1.0", "0.0.0", `0.${randomInt(0, 100)}.${randomInt(0, 100)}`]) {
      assert.throws(() => nextBeta(base, [`v${base}-beta.1`]), new RegExp(`^Error: 基础号 ${base.replaceAll(".", "\\.")} 的主版本小于 1`), base);
    }
  });

  // 补丁段留给正式版补丁：基础号用过 X.Y.1，正式版补丁 X.Y.1 就与它撞号
  it("基础号的补丁段不为 0 时拒绝，已有这个基础号的 tag 也一样", () => {
    for (const base of ["1.0.1", "2.3.4", "1.10.1", "1.0.9007199254740993", `${randomInt(1, 100)}.${randomInt(0, 100)}.${randomInt(1, 100)}`]) {
      assert.throws(
        () => nextBeta(base, [`v${base}-beta.1`]),
        {
          message: `基础号 ${base} 的补丁段不为 0：基础号是下一个要发的正式版号，应为 X.Y.0；补丁段留给正式版补丁，拿它作基础号会与正式版补丁 ${base} 撞号`,
        },
        base,
      );
    }
  });
});

describe("命令行入口", () => {
  const run = (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });
  let nextCase = 0;

  function bootstrapFixture(bytes = randomBytes(randomInt(1, 8192)), fileName = FILE_NAME) {
    const dir = join(root, String(nextCase++));
    mkdirSync(dir);
    const bootstrap = join(dir, fileName);
    writeFileSync(bootstrap, bytes);
    writeFileSync(`${bootstrap}.sig`, `${SIGNATURE}\n`);
    return { dir, bootstrap, manifest: join(dir, "latest.json") };
  }

  function recordFixture(rows) {
    const dir = join(root, String(nextCase++));
    mkdirSync(dir);
    const path = join(dir, "mirror-record.tsv");
    writeFileSync(path, recordOf(rows));
    return path;
  }

  // 三个桶都传上了这个键
  const okRecord = (key) => recordFixture(ALL_MIRRORS.map((name) => [name, "ok", key]));

  it("key 打印对象键", () => {
    const result = run("key", VERSION, RUN, FILE_NAME);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `${KEY}\n`);
    const beta = run("key", "1.0.0-beta.2", "19283746501-3", "Petalfall-Installer-1.0.0-beta.2-x64.exe");
    assert.equal(beta.status, 0, beta.stderr);
    assert.equal(beta.stdout, "beta/1.0.0-beta.2-19283746501-3/Petalfall-Installer-1.0.0-beta.2-x64.exe\n");
  });

  it("upload-targets 每个桶一行，字段用 tab 分隔", () => {
    const result = run("upload-targets", ACCOUNT);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      result.stdout,
      [
        "cn\toss\tpetalfall-dl-cn\thttps://s3.oss-cn-hangzhou.aliyuncs.com\tcn-hangzhou",
        "hk\toss\tpetalfall-dl\thttps://s3.oss-cn-hongkong.aliyuncs.com\tcn-hongkong",
        `global\tr2\tpetalfall-dl\thttps://${ACCOUNT}.r2.cloudflarestorage.com\tauto`,
        "",
      ].join("\n"),
    );
  });

  it("upload-targets --only 只打印点名的桶，只点 OSS 的桶时不要账户 ID", () => {
    const cn = run("upload-targets", "--only", "cn");
    assert.equal(cn.status, 0, cn.stderr);
    assert.equal(cn.stdout, "cn\toss\tpetalfall-dl-cn\thttps://s3.oss-cn-hangzhou.aliyuncs.com\tcn-hangzhou\n");
    const both = run("upload-targets", "--only", "global,hk", ACCOUNT);
    assert.equal(both.status, 0, both.stderr);
    assert.equal(both.stdout, `hk\toss\tpetalfall-dl\thttps://s3.oss-cn-hongkong.aliyuncs.com\tcn-hongkong\nglobal\tr2\tpetalfall-dl\thttps://${ACCOUNT}.r2.cloudflarestorage.com\tauto\n`);
  });

  it("upload-targets --only 点了 R2 却没给账户 ID、点名拼错或参数不对时退出非 0，什么都不打印", () => {
    for (const [args, message] of [
      [["--only", "global"], /要处理的桶里有 R2 的 global，必须给 R2 账户 ID/],
      [["--only", "cn,"], /桶名 "" 不在 cn、hk、global 之列/],
      [["--only", "cn,cn"], /桶 cn 重复/],
      [["--only"], /用法：/],
      [["--only", "cn", ACCOUNT, ACCOUNT], /用法：/],
      [["--only", ""], /用法：/],
    ]) {
      const result = run("upload-targets", ...args);
      assert.notEqual(result.status, 0, args.join(" "));
      assert.match(result.stderr, message, args.join(" "));
      assert.equal(result.stdout, "", args.join(" "));
    }
  });

  it("mirror-urls 每个桶一行源名和地址", () => {
    const result = run("mirror-urls", KEY);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `cn\t${CN}\nhk\t${HK}\nglobal\t${GLOBAL}\n`);
  });

  it("optional-mirrors 打印键所在通道允许缺的桶：dev 只有 cn，beta 什么都不打印", () => {
    const dev = run("optional-mirrors", KEY);
    assert.equal(dev.status, 0, dev.stderr);
    assert.equal(dev.stdout, "cn\n");
    const trial = run("optional-mirrors", `dev/trial-${RUN}/sample-${RUN}.bin`);
    assert.equal(trial.status, 0, trial.stderr);
    assert.equal(trial.stdout, "cn\n");
    const beta = run("optional-mirrors", BETA_KEY);
    assert.equal(beta.status, 0, beta.stderr);
    assert.equal(beta.stdout, "");
  });

  it("optional-mirrors 的键不在三个通道的前缀下时退出非 0，什么都不打印：空输出在脚本里就是一个都不许缺，不能拿它兜认不出的键", () => {
    for (const key of [`release/${VERSION}-${RUN}/${FILE_NAME}`, `/${KEY}`, "dev/a"]) {
      const result = run("optional-mirrors", key);
      assert.notEqual(result.status, 0, key);
      assert.match(result.stderr, /对象键应为 <通道>\/<目录>\/<文件名>/);
      assert.equal(result.stdout, "");
    }
  });

  it("build 写出的清单带签名文件的内容、引导程序的字节数和这次提交，validate 照它通过", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    const commit = randomBytes(20).toString("hex");
    const before = Date.now();
    const record = okRecord(KEY);
    const built = run("build", VERSION, RUN, bootstrap, REPO, TAG, commit, record, out);
    assert.equal(built.status, 0, built.stderr);
    assert.equal(built.stdout, "");

    const written = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(written.notes, `dev 分支 ${commit.slice(0, 8)} 的自动构建`);
    const published = Date.parse(written.pub_date);
    assert.ok(published >= before - 1000 && published <= Date.now(), written.pub_date);
    assert.deepEqual(written.platforms, {
      "windows-x86_64": {
        signature: SIGNATURE,
        url: GITHUB,
        "x-size": statSync(bootstrap).size,
        "x-sources": [
          { name: "cn", url: CN },
          { name: "hk", url: HK },
          { name: "global", url: GLOBAL },
          { name: "github", url: GITHUB },
        ],
      },
    });

    const validated = run("validate", out, VERSION, RUN, bootstrap, REPO, TAG, record);
    assert.equal(validated.status, 0, validated.stderr);
    assert.equal(validated.stdout, `清单校验通过：${VERSION}，cn、hk、global、github\n`);
  });

  it("dev 的上传记录里 cn 没传上引导程序时，build 写出的清单不列 cn，validate 照同一份记录通过", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    const installerKey = `dev/${VERSION}-${RUN}/Petalfall_${VERSION}_x64-setup.exe`;
    const record = recordFixture([
      ["cn", "failed", KEY],
      ["hk", "ok", KEY],
      ["global", "ok", KEY],
      ["cn", "failed", installerKey],
      ["hk", "ok", installerKey],
      ["global", "ok", installerKey],
    ]);
    const built = run("build", VERSION, RUN, bootstrap, REPO, TAG, commit(), record, out);
    assert.equal(built.status, 0, built.stderr);
    const entry = JSON.parse(readFileSync(out, "utf8")).platforms["windows-x86_64"];
    assert.deepEqual(entry["x-sources"], [
      { name: "hk", url: HK },
      { name: "global", url: GLOBAL },
      { name: "github", url: GITHUB },
    ]);
    assert.equal(entry.url, GITHUB);

    const validated = run("validate", out, VERSION, RUN, bootstrap, REPO, TAG, record);
    assert.equal(validated.status, 0, validated.stderr);
    assert.equal(validated.stdout, `清单校验通过：${VERSION}，hk、global、github\n`);

    // 换一份三个桶都传上的记录来比：清单少了 cn，说明它不是照这份记录生成的
    const stale = run("validate", out, VERSION, RUN, bootstrap, REPO, TAG, okRecord(KEY));
    assert.notEqual(stale.status, 0);
    assert.match(stale.stderr, /x-sources 缺源 cn/);
    assert.equal(stale.stdout, "");
  });

  it("validate 拿 cn 没传上的记录比列了 cn 的清单时退出非 0", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    assert.equal(run("build", VERSION, RUN, bootstrap, REPO, TAG, commit(), okRecord(KEY), out).status, 0);
    const record = recordFixture([
      ["cn", "failed", KEY],
      ["hk", "ok", KEY],
      ["global", "ok", KEY],
    ]);
    const result = run("validate", out, VERSION, RUN, bootstrap, REPO, TAG, record);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /x-sources 列了这次没有传上的源 cn/);
    assert.equal(result.stdout, "");
  });

  it("build 在上传记录不全、不许缺的桶没传上或记录文件不存在时退出非 0，不写清单", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    for (const [record, message] of [
      [recordFixture([["hk", "ok", KEY], ["global", "ok", KEY]]), `上传记录里没有 cn 传 ${KEY} 的结果`],
      [recordFixture([["cn", "ok", KEY], ["hk", "failed", KEY], ["global", "ok", KEY]]), "dev 通道上 hk 不许缺，没有传上就不能发版"],
      [recordFixture([["cn", "ok", KEY], ["hk", "ok", KEY], ["global", "failed", KEY]]), "dev 通道上 global 不许缺，没有传上就不能发版"],
      [join(root, "missing-record.tsv"), "ENOENT"],
    ]) {
      const result = run("build", VERSION, RUN, bootstrap, REPO, TAG, commit(), record, out);
      assert.notEqual(result.status, 0, message);
      assert.ok(result.stderr.includes(message), result.stderr);
      assert.equal(result.stdout, "");
      assert.throws(() => statSync(out), { code: "ENOENT" });
    }
  });

  it("build 给 beta 版本时 cn 没传上也不写清单：beta 哪个桶都不许缺", () => {
    const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
    const record = recordFixture([
      ["cn", "failed", BETA_KEY],
      ["hk", "ok", BETA_KEY],
      ["global", "ok", BETA_KEY],
    ]);
    const result = run("build", BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, commit(), record, out, notesFixture("说明"));
    assert.notEqual(result.status, 0);
    assert.ok(result.stderr.includes("beta 通道上 cn 不许缺，没有传上就不能发版"), result.stderr);
    assert.throws(() => statSync(out), { code: "ENOENT" });
  });

  it("validate 拿另一个引导程序比时退出非 0：x-size 对不上", () => {
    const bytes = randomBytes(randomInt(2, 8192));
    const { bootstrap, manifest: out } = bootstrapFixture(bytes);
    const record = okRecord(KEY);
    assert.equal(run("build", VERSION, RUN, bootstrap, REPO, TAG, randomBytes(20).toString("hex"), record, out).status, 0);
    writeFileSync(bootstrap, bytes.subarray(1));
    const result = run("validate", out, VERSION, RUN, bootstrap, REPO, TAG, record);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, new RegExp(`x-size 是 ${bytes.length}，引导程序实际 ${bytes.length - 1} 字节`));
    assert.equal(result.stdout, "");
  });

  it("validate 用另一次运行的标识比时退出非 0：读回验的和清单写的不是同一批对象", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    assert.equal(run("build", VERSION, RUN, bootstrap, REPO, TAG, randomBytes(20).toString("hex"), okRecord(KEY), out).status, 0);
    // 同一运行的下一次重跑；运行次数相同、运行号不同的另一次运行。上传记录跟着那次运行走，拦下它的是清单里的路径
    for (const other of [`${RUN_ID}-${RUN_ATTEMPT + 1}`, `${RUN_ID + randomInt(1, 1000)}-${RUN_ATTEMPT}`]) {
      const record = okRecord(`dev/${VERSION}-${other}/${FILE_NAME}`);
      const result = run("validate", out, VERSION, other, bootstrap, REPO, TAG, record);
      assert.notEqual(result.status, 0, other);
      assert.ok(result.stderr.includes(`源 cn 的路径是 /${KEY}，应为 /dev/${VERSION}-${other}/${FILE_NAME}`), result.stderr);
      assert.equal(result.stdout, "");
    }
  });

  // 工作流漏改、照旧只传 $GITHUB_RUN_ATTEMPT 时要在上传之前停下，不能往桶里写出旧格式的键
  it("key、build、validate 只拿到运行次数时退出非 0，build 不写清单", () => {
    const attemptOnly = String(RUN_ATTEMPT);
    const message = `运行标识应为 <运行号>-<运行次数>（$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT），两段都是不带前导零的正整数："${attemptOnly}"`;
    const key = run("key", BETA_VERSION, attemptOnly, BETA_FILE);
    assert.notEqual(key.status, 0);
    assert.ok(key.stderr.includes(message), key.stderr);
    assert.equal(key.stdout, "");

    const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
    const record = okRecord(BETA_KEY);
    const built = run("build", BETA_VERSION, attemptOnly, bootstrap, REPO, BETA_TAG, commit(), record, out, notesFixture("说明"));
    assert.notEqual(built.status, 0);
    assert.ok(built.stderr.includes(message), built.stderr);
    assert.throws(() => statSync(out), { code: "ENOENT" });

    assert.equal(run("build", BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, commit(), record, out, notesFixture("说明")).status, 0);
    const validated = run("validate", out, BETA_VERSION, attemptOnly, bootstrap, REPO, BETA_TAG, record);
    assert.notEqual(validated.status, 0);
    assert.ok(validated.stderr.includes(message), validated.stderr);
    assert.equal(validated.stdout, "");
  });

  it("build 的提交不是 40 位十六进制时退出非 0，不写清单", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    const result = run("build", VERSION, RUN, bootstrap, REPO, TAG, "0123abcd", okRecord(KEY), out);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /提交应为 40 位十六进制/);
    assert.throws(() => statSync(out), { code: "ENOENT" });
  });

  function notesFixture(content) {
    const dir = join(root, String(nextCase++));
    mkdirSync(dir);
    const path = join(dir, "notes.md");
    writeFileSync(path, content);
    return path;
  }

  const commit = () => randomBytes(20).toString("hex");

  it("build 给 beta 版本写出的清单带说明文件去掉首尾空白后的内容，validate 照它通过", () => {
    const body = `修复了启动时的闪退 ${randomBytes(4).toString("hex")}\n\n- 第二条\n- 第三条`;
    // 4000 个码位恰好在上限上；带 BOM 和首尾空白的文件同样只取正文
    for (const [content, notes] of [
      [`\n  ${body}\n\n`, body],
      [`﻿${body}\n`, body],
      [`\n${"说".repeat(4000)}\n`, "说".repeat(4000)],
    ]) {
      const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
      const record = okRecord(BETA_KEY);
      const built = run("build", BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, commit(), record, out, notesFixture(content));
      assert.equal(built.status, 0, built.stderr);
      assert.equal(built.stdout, "");
      const written = JSON.parse(readFileSync(out, "utf8"));
      assert.equal(written.version, BETA_VERSION);
      assert.equal(written.notes, notes);
      assert.deepEqual(written.platforms, {
        "windows-x86_64": { signature: SIGNATURE, url: BETA_GITHUB, "x-size": statSync(bootstrap).size, "x-sources": BETA_SOURCES },
      });

      const validated = run("validate", out, BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, record);
      assert.equal(validated.status, 0, validated.stderr);
      assert.equal(validated.stdout, `清单校验通过：${BETA_VERSION}，cn、hk、global、github\n`);
    }
  });

  it("build 给 dev 版本传说明文件时退出非 0，不写清单：dev 的说明固定是提交号", () => {
    const { bootstrap, manifest: out } = bootstrapFixture();
    const notes = notesFixture("说明");
    const result = run("build", VERSION, RUN, bootstrap, REPO, TAG, commit(), okRecord(KEY), out, notes);
    assert.notEqual(result.status, 0);
    assert.ok(result.stderr.includes(`dev 版本的说明固定写提交号，不收说明文件：${notes}`), result.stderr);
    assert.throws(() => statSync(out), { code: "ENOENT" });
  });

  it("build 给 beta 版本不传说明文件时退出非 0，不写清单", () => {
    const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
    const result = run("build", BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, commit(), okRecord(BETA_KEY), out);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, new RegExp(`beta 版本 ${BETA_VERSION.replaceAll(".", "\\.")} 必须给说明文件`));
    assert.throws(() => statSync(out), { code: "ENOENT" });
  });

  it("build 的 beta 说明文件为空、只有空白、超过 4000 个码位或不是 UTF-8 时退出非 0，不写清单", () => {
    for (const [content, message] of [
      ["", /去掉首尾空白后是空的/],
      [" \n\t\r\n﻿", /去掉首尾空白后是空的/],
      [`${"说".repeat(4001)}\n`, /有 4001 个字符，超过 4000/],
      ["\u{1D11E}".repeat(4001), /有 4001 个字符，超过 4000/],
      // 截断的多字节字符、UTF-8 编出来的代理项、单独的 0xff
      [Buffer.from([0xe4, 0xbf, 0x0a]), /不是合法的 UTF-8/],
      [Buffer.concat([Buffer.from("修复"), Buffer.from([0xed, 0xa0, 0x80])]), /不是合法的 UTF-8/],
      [Buffer.from([0x61, 0xff]), /不是合法的 UTF-8/],
    ]) {
      const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
      const result = run("build", BETA_VERSION, RUN, bootstrap, REPO, BETA_TAG, commit(), okRecord(BETA_KEY), out, notesFixture(content));
      assert.notEqual(result.status, 0, String(message));
      assert.match(result.stderr, message);
      assert.throws(() => statSync(out), { code: "ENOENT" });
    }
  });

  it("build 的 beta tag 不是 v<版本> 时退出非 0，不写清单", () => {
    const { bootstrap, manifest: out } = bootstrapFixture(undefined, BETA_FILE);
    const result = run("build", BETA_VERSION, RUN, bootstrap, REPO, TAG, commit(), okRecord(BETA_KEY), out, notesFixture("说明"));
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /的 tag 应为 v/);
    assert.throws(() => statSync(out), { code: "ENOENT" });
  });

  // 正式版的发布作业在分支演练里跑不到，清单这一段先在这里走通
  it("build 给正式版写出的清单桶源在 stable/ 下、url 是 v<版本> 的附件，validate 照它通过", () => {
    const { bootstrap, manifest: out } = bootstrapFixture(undefined, STABLE_FILE);
    const record = okRecord(STABLE_KEY);
    const built = run("build", STABLE_VERSION, RUN, bootstrap, REPO, STABLE_TAG, commit(), record, out, notesFixture("首个正式版\n"));
    assert.equal(built.status, 0, built.stderr);
    const written = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(written.version, STABLE_VERSION);
    assert.equal(written.notes, "首个正式版");
    assert.deepEqual(written.platforms, {
      "windows-x86_64": { signature: SIGNATURE, url: STABLE_GITHUB, "x-size": statSync(bootstrap).size, "x-sources": STABLE_SOURCES },
    });
    const validated = run("validate", out, STABLE_VERSION, RUN, bootstrap, REPO, STABLE_TAG, record);
    assert.equal(validated.status, 0, validated.stderr);
    assert.equal(validated.stdout, `清单校验通过：${STABLE_VERSION}，cn、hk、global、github\n`);
  });

  it("build 给正式版时缺说明文件、tag 不是 v<版本> 或 cn 没传上都退出非 0，不写清单", () => {
    const missingCn = recordFixture([
      ["cn", "failed", STABLE_KEY],
      ["hk", "ok", STABLE_KEY],
      ["global", "ok", STABLE_KEY],
    ]);
    for (const [tag, record, notes, message] of [
      [STABLE_TAG, okRecord(STABLE_KEY), [], `stable 版本 ${STABLE_VERSION} 必须给说明文件`],
      [TAG, okRecord(STABLE_KEY), [notesFixture("说明")], `stable 版本 ${STABLE_VERSION} 的 tag 应为 ${STABLE_TAG}，实际 "${TAG}"`],
      [STABLE_TAG, missingCn, [notesFixture("说明")], "stable 通道上 cn 不许缺，没有传上就不能发版"],
    ]) {
      const { bootstrap, manifest: out } = bootstrapFixture(undefined, STABLE_FILE);
      const result = run("build", STABLE_VERSION, RUN, bootstrap, REPO, tag, commit(), record, out, ...notes);
      assert.notEqual(result.status, 0, message);
      assert.ok(result.stderr.includes(message), result.stderr);
      assert.throws(() => statSync(out), { code: "ENOENT" });
    }
  });

  it("compare 打印 -1、0 或 1", () => {
    for (const [a, b, printed] of [
      ["1.0.0-beta.2", "1.0.0-beta.10", "-1"],
      ["1.0.0-beta.1", "0.1.0-dev.37", "1"],
      ["1.0.0+a", "1.0.0", "0"],
    ]) {
      const result = run("compare", a, b);
      assert.equal(result.status, 0, result.stderr);
      assert.equal(result.stdout, `${printed}\n`, `${a} 对 ${b}`);
    }
  });

  it("compare 的参数不是 semver 时退出非 0，什么都不打印：工作流不能把它当成「不更新」", () => {
    const result = run("compare", "v1.0.0-beta.1", "1.0.0-beta.1");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /不是 semver 版本号："v1\.0\.0-beta\.1"/);
    assert.equal(result.stdout, "");
  });

  it("next-beta 从 tag 列表文件里算下一个序号，CRLF 换行照样认", () => {
    for (const [content, printed] of [
      ["v1.0.0-beta.1\nv1.0.0-beta.4\nv1.0.1-beta.9\ndev-build\n", "5"],
      ["v1.0.0-beta.2\r\nv1.0.0-beta.7\r\n", "8"],
      ["", "1"],
    ]) {
      const tags = notesFixture(content);
      const result = run("next-beta", "1.0.0", tags);
      assert.equal(result.status, 0, result.stderr);
      assert.equal(result.stdout, `${printed}\n`, JSON.stringify(content));
    }
  });

  it("next-beta 的基础号不合法或 tag 列表文件不存在时退出非 0，什么都不打印", () => {
    const tags = notesFixture("v0.1.0-beta.1\n");
    for (const [args, message] of [
      [["0.1.0", tags], /基础号 0\.1\.0 的主版本小于 1/],
      [["1.0.1", tags], /基础号 1\.0\.1 的补丁段不为 0/],
      [["1.0.0-beta.1", tags], /基础号应为 X\.Y\.Z/],
      [["1.0.0", join(root, "missing-tags.txt")], /ENOENT/],
    ]) {
      const result = run("next-beta", ...args);
      assert.notEqual(result.status, 0, args.join(" "));
      assert.match(result.stderr, message);
      assert.equal(result.stdout, "");
    }
  });

  it("参数个数不对或子命令不认识时退出非 0 并提示用法：工作流漏传参数不能被当成成功", () => {
    const build = ["build", VERSION, RUN, "boot.exe", REPO, TAG, "0".repeat(40)];
    for (const args of [
      [],
      ["key", VERSION, RUN],
      ["mirror-urls"],
      ["optional-mirrors"],
      ["optional-mirrors", KEY, KEY],
      ["upload-targets", ACCOUNT, ACCOUNT],
      ["validate", "x"],
      // 没跟着改、照旧不传上传记录的 validate 与 dev 的 build
      ["validate", "latest.json", VERSION, RUN, "boot.exe", REPO, TAG],
      [...build, "out.json"],
      ["publish", KEY],
      build,
      [...build, "record.tsv", "out.json", "notes.md", "extra"],
      ["compare", "1.0.0"],
      ["compare", "1.0.0", "1.0.0", "1.0.0"],
      ["next-beta", "1.0.0"],
      ["next-beta", "1.0.0", "tags.txt", "extra"],
    ]) {
      const result = run(...args);
      assert.notEqual(result.status, 0, args.join(" "));
      assert.match(result.stderr, /用法：/);
      assert.equal(result.stdout, "");
    }
  });

  it("参数里有空串时同样拒绝，可选的说明文件也一样", () => {
    assert.throws(() => runCommand(["key", VERSION, "", FILE_NAME]), /^Error: 用法：/);
    assert.throws(() => runCommand(["build", BETA_VERSION, RUN, "boot.exe", REPO, BETA_TAG, "0".repeat(40), "record.tsv", "out.json", ""]), /^Error: 用法：/);
    assert.throws(() => runCommand(["build", VERSION, RUN, "boot.exe", REPO, TAG, "0".repeat(40), "", "out.json"]), /^Error: 用法：/);
    assert.throws(() => runCommand(["validate", "latest.json", VERSION, RUN, "boot.exe", REPO, TAG, ""]), /^Error: 用法：/);
  });
});
