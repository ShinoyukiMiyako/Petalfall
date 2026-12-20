// 吊销列表校验、验签、读回脚本的单元测试，以及 .github/workflows/revocations.yml 与客户端之间的契约测试。
// 工作流只能靠真跑验证，下面几处一旦走样，要么吊销列表签名误带 --app-version 破坏与自更新签名的隔离，
// 要么发布私钥泄露到非审批作业，要么分发地址与客户端 REVOCATION_ENDPOINTS 脱节。

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomBytes, randomInt, sign } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import { compareVersions as distCompareVersions } from "./dev-distribution.mjs";
import { lockedCliIntegrities } from "./locked-cli.mjs";
import {
  RELEASE_KEY_NUMBER,
  REVOCATION_CN_TARGET,
  REVOCATION_ENDPOINTS,
  REVOCATION_FILE_NAME,
  REVOCATION_FORMAT,
  REVOCATION_MAX_BYTES,
  REVOCATION_RELEASE_TAG,
  REVOCATION_SIGNATURE_MAX_BYTES,
  REVOCATION_SOURCES,
  buildCanonicalRevocations,
  buildHkBundle,
  checkOnlineSerial,
  compareVersions,
  decodePubkey,
  lockedCliVersion,
  main,
  parsePublishedList,
  validateRevocationBytes,
  verifyReadback,
  verifyRevocationSignature,
} from "./revocations.mjs";
import { verifyTrustedComment } from "./verify-update-signature.mjs";
import {
  blockOf,
  codeOf,
  exposedOf,
  job,
  jobBlock,
  jobKeys,
  jobLines,
  jobNames,
  parseWorkflow,
  secretsIn,
  stepKeys,
  steps,
  structure,
  tokenRefs,
} from "./workflow-lines.mjs";

const REPO_ROOT = new URL("../../", import.meta.url);
const SCRIPT = fileURLToPath(new URL("./revocations.mjs", import.meta.url));
const INITIAL_LIST_PATH = fileURLToPath(new URL(".github/revocations/revocations.json", REPO_ROOT));
const RELEASE_PUBKEY_PATH = fileURLToPath(new URL(".github/release-updater.pub", REPO_ROOT));
const LOCK_PATH = fileURLToPath(new URL("app/pnpm-lock.yaml", REPO_ROOT));
const WORKFLOW = readFileSync(new URL(".github/workflows/revocations.yml", REPO_ROOT), "utf8").replace(/\r\n/g, "\n");
const REVOCATION_RS = readFileSync(new URL("app/src-tauri/src/revocation.rs", REPO_ROOT), "utf8");

const FLOW_ALLOWED = [
  "permissions: {}",
  "needs: [validate, sign]",
  "needs: [validate, sign, publish-cn, publish-github, publish-hk]",
];

const PARSED = parseWorkflow(WORKFLOW, FLOW_ALLOWED);
const LINES = PARSED.lines;
const CODE = codeOf(LINES);

const root = mkdtempSync(join(tmpdir(), "revocations-test-"));
after(() => rmSync(root, { recursive: true, force: true }));

function keypair() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  return {
    keyId: randomBytes(8),
    raw: Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url"),
    privateKey,
  };
}

const testKey = keypair();

function otherKeyId(base = testKey.keyId) {
  for (;;) {
    const candidate = randomBytes(8);
    if (!candidate.equals(base)) return candidate;
  }
}

const wrap = (text) => Buffer.from(text, "utf8").toString("base64");

function makePubkeyText(keyId, raw) {
  const bin = Buffer.concat([Buffer.from("Ed"), keyId, raw]);
  return wrap(`untrusted comment: minisign public key: ${keyId.toString("hex").toUpperCase()}\n${bin.toString("base64")}\n`);
}

function makeSignatureText(
  data,
  trusted,
  { signer = testKey, keyId = signer.keyId, algorithm = "ED", trustedLine = `trusted comment: ${trusted}` } = {},
) {
  const message = algorithm === "ED" ? createHash("blake2b512").update(data).digest() : data;
  const fileSignature = sign(null, message, signer.privateKey);
  const globalSignature = sign(null, Buffer.concat([fileSignature, Buffer.from(trusted, "utf8")]), signer.privateKey);
  const bin = Buffer.concat([Buffer.from(algorithm), keyId, fileSignature]);
  return wrap(`untrusted comment: signature from tauri secret key\n${bin.toString("base64")}\n${trustedLine}\n${globalSignature.toString("base64")}\n`);
}

const testPubkeyText = makePubkeyText(testKey.keyId, testKey.raw);
const makeComment = (...fields) => [`timestamp:${randomInt(1_700_000_000, 2_000_000_000)}`, ...fields].join("\t");

function listBytesOf(doc) {
  return Buffer.from(`${JSON.stringify(doc, null, 2)}\n`, "utf8");
}

function sampleList({ serial = 1, issued_at = "2026-12-20T08:00:00Z", entries = [] } = {}) {
  return { format: REVOCATION_FORMAT, serial, issued_at, entries };
}

function mockResponse(status, body, { contentType = "application/json; charset=utf-8" } = {}) {
  const buf = body === undefined ? Buffer.alloc(0) : Buffer.isBuffer(body) ? body : Buffer.from(body, "utf8");
  return new Response(status === 204 ? null : buf, {
    status,
    headers: contentType === null ? {} : { "content-type": contentType },
  });
}

function makeDeps(fetchImpl) {
  const stdout = [];
  const stderr = [];
  return {
    stdout,
    stderr,
    deps: {
      fetch: fetchImpl,
      sleep: async () => {},
      pubkey: () => testPubkeyText,
      env: {},
      out: (line) => stdout.push(line),
      err: (line) => stderr.push(line),
    },
  };
}

describe("初始吊销列表文件", () => {
  it("仓库中的 .github/revocations/revocations.json 符合编号 1 空条目规范且已是规范化字节", () => {
    const raw = readFileSync(INITIAL_LIST_PATH);
    // Windows 默认 autocrlf 检出可能将索引中的 LF 转为 CRLF，比较规范化字节前统一折为 LF。
    const normalized = Buffer.from(raw.toString("utf8").replace(/\r\n/g, "\n"), "utf8");
    const info = validateRevocationBytes(raw);
    assert.equal(info.format, REVOCATION_FORMAT);
    assert.equal(info.serial, 1);
    assert.equal(info.entriesCount, 0);
    const built = buildCanonicalRevocations(raw);
    assert.equal(
      normalized.equals(built.bytes),
      true,
      "初始列表应与规范化输出逐字节一致（LF、两空格缩进、末尾换行）",
    );
  });

  it("发布公钥文件 .github/release-updater.pub 密钥号为 aeeab33bdc36d624", () => {
    const { keyNumber } = decodePubkey(readFileSync(RELEASE_PUBKEY_PATH, "utf8"));
    assert.equal(keyNumber.toString("hex"), RELEASE_KEY_NUMBER);
    assert.equal(RELEASE_KEY_NUMBER, "aeeab33bdc36d624");
  });
});

describe("格式校验与规范化构建", () => {
  it("接受全部合法条目种类：project、version、file 与三级 switch", () => {
    const sha1 = "0123456789abcdef0123456789abcdef01234567";
    const sha512 = "a".repeat(128);
    const bytes = listBytesOf(
      sampleList({
        serial: 3,
        entries: [
          { kind: "project", action: "block", platform: "modrinth", project_id: "AANobbMI" },
          { kind: "version", action: "block", platform: "curseforge", project_id: "925200", version_id: "5512345" },
          { kind: "file", action: "block", sha1, sha512 },
          { kind: "file", action: "block", sha1 },
          { kind: "file", action: "block", sha512 },
          { kind: "switch", action: "stop_auto", from: "1.0.0-beta.1", to: "1.0.2" },
          { kind: "switch", action: "stop_apply", from: "1.0.0" },
          { kind: "switch", action: "stop_apply", to: "2.0.0" },
          { kind: "switch", action: "stop_source", platform: "curseforge" },
          { kind: "switch", action: "stop_source", platform: "modrinth", from: "1.0.0", to: "1.0.0" },
        ],
      }),
    );
    const info = validateRevocationBytes(bytes);
    assert.equal(info.serial, 3);
    assert.equal(info.entriesCount, 10);
    const built = buildCanonicalRevocations(bytes);
    assert.equal(built.serial, 3);
    assert.equal(built.entriesCount, 10);
  });

  // 样例公钥与客户端 revocation.rs、minisign.rs 的测试用的是同一把
  it("接受 signer_key 条目，公钥原样写进规范化列表；客户端解不开的公钥一律拒收", () => {
    const public_key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const entry = { kind: "signer_key", action: "block", public_key };
    const bytesOf = (value) => listBytesOf(sampleList({ serial: 2, entries: [value] }));
    const built = JSON.parse(buildCanonicalRevocations(bytesOf({ public_key, action: "block", kind: "signer_key" })).bytes.toString("utf8"));
    assert.deepEqual(built.entries, [entry]);

    const raw = Buffer.from(public_key, "base64");
    const prehashed = Buffer.from(raw);
    prehashed.write("ED");
    const { public_key: _, ...missing } = entry;
    for (const [value, reason] of [
      [missing, /第 1 条条目的键应为 action、kind、public_key/],
      [{ ...entry, platform: "modrinth" }, /第 1 条条目的键应为 action、kind、public_key/],
      [{ ...entry, action: "warn" }, /action 应为 block/],
      [{ ...entry, public_key: 42 }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: "" }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: ` ${public_key}` }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: `${public_key.slice(0, 28)}\n${public_key.slice(28)}` }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: `${public_key.slice(0, 55)}_` }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: raw.subarray(0, 41).toString("base64") }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: makePubkeyText(testKey.keyId, testKey.raw) }, /56 个标准 base64 字符/],
      [{ ...entry, public_key: prehashed.toString("base64") }, /算法标记应为 Ed，实际为 "ED"/],
    ]) {
      assert.throws(() => validateRevocationBytes(bytesOf(value)), reason, JSON.stringify(value));
    }
  });

  it("拒收超长、空字节、非法 UTF-8、非 JSON 与非对象顶层", () => {
    assert.throws(() => validateRevocationBytes(Buffer.alloc(0)), /不能为空/);
    assert.throws(() => validateRevocationBytes(Buffer.alloc(REVOCATION_MAX_BYTES + 1, 0x20)), /超过上限/);
    assert.throws(() => validateRevocationBytes(Buffer.from([0xff, 0xfe])), /UTF-8/);
    assert.throws(() => validateRevocationBytes(Buffer.from("{not-json")), /JSON/);
    assert.throws(() => validateRevocationBytes(Buffer.from("[]")), /JSON 对象/);
  });

  it("拒收错误的顶层字段：format、serial、issued_at、entries 与多余键", () => {
    assert.throws(() => validateRevocationBytes(listBytesOf({ ...sampleList(), format: "other" })), /format/);
    for (const serial of [0, -1, 1.5, "1", null]) {
      assert.throws(() => validateRevocationBytes(listBytesOf({ ...sampleList(), serial })), /serial/);
    }
    for (const issued_at of ["", "2026-12-20", "2026-02-30T00:00:00Z", "2026-12-20T08:00:00+08:00", 123]) {
      assert.throws(() => validateRevocationBytes(listBytesOf({ ...sampleList(), issued_at })), /issued_at/);
    }
    assert.throws(() => validateRevocationBytes(listBytesOf({ ...sampleList(), entries: {} })), /entries/);
    assert.throws(() => validateRevocationBytes(listBytesOf({ ...sampleList(), extra: 1 })), /吊销列表顶层的键应为/);
  });

  it("拒收非法条目：未知种类、未知动作、无效平台、非法哈希、倒置版本区间与多余字段", () => {
    const badEntries = [
      ["非对象条目", "bad"],
      ["未知 kind", { kind: "unknown", action: "block" }],
      ["project 动作不对", { kind: "project", action: "warn", platform: "modrinth", project_id: "abc" }],
      ["project 平台不对", { kind: "project", action: "block", platform: "other", project_id: "abc" }],
      ["project 缺 project_id", { kind: "project", action: "block", platform: "modrinth", project_id: "  " }],
      ["project 多余键", { kind: "project", action: "block", platform: "modrinth", project_id: "abc", extra: true }],
      ["version 缺 version_id", { kind: "version", action: "block", platform: "curseforge", project_id: "1" }],
      ["file 两个哈希都缺", { kind: "file", action: "block" }],
      ["file sha1 含大写", { kind: "file", action: "block", sha1: "A".repeat(40) }],
      ["file sha1 长度不对", { kind: "file", action: "block", sha1: "a".repeat(39) }],
      ["file sha512 长度不对", { kind: "file", action: "block", sha512: "b".repeat(127) }],
      ["switch 未知动作", { kind: "switch", action: "stop_everything" }],
      ["switch stop_source 缺平台", { kind: "switch", action: "stop_source" }],
      ["switch stop_auto 带了平台", { kind: "switch", action: "stop_auto", platform: "modrinth" }],
      ["switch 非法 semver", { kind: "switch", action: "stop_auto", from: "v1.0.0" }],
      ["switch 区间下界大于上界", { kind: "switch", action: "stop_apply", from: "1.0.2", to: "1.0.1" }],
    ];
    for (const [label, entry] of badEntries) {
      assert.throws(() => validateRevocationBytes(listBytesOf(sampleList({ entries: [entry] }))), label);
    }
  });

  it("parsePublishedList 读公网已发布列表时忽略不认识的顶层键，但仍校验 format 与正整数 serial", () => {
    const bytes = listBytesOf({ ...sampleList({ serial: 9 }), future_field: "ok" });
    const parsed = parsePublishedList(bytes);
    assert.equal(parsed.serial, 9);
    assert.throws(() => parsePublishedList(listBytesOf({ ...sampleList({ serial: 0 }) })), /serial/);
  });

  it("compareVersions 与 dev-distribution.mjs 的 semver 比较完全一致", () => {
    const pairs = [
      ["1.0.0-beta.1", "1.0.0-beta.2"],
      ["1.0.0-beta.2", "1.0.0-beta.10"],
      ["1.0.0-beta.1", "1.0.0-dev.1"],
      ["1.0.0-dev.99", "1.0.0"],
      ["1.0.0", "1.0.1"],
      ["1.0.0+build.1", "1.0.0+build.2"],
    ];
    for (const [a, b] of pairs) {
      assert.equal(compareVersions(a, b), distCompareVersions(a, b), `${a} vs ${b}`);
      assert.equal(compareVersions(b, a), distCompareVersions(b, a), `${b} vs ${a}`);
    }
  });
});

describe("签名校验与隔离规则", () => {
  const bytes = listBytesOf(sampleList({ serial: 2 }));

  it("同时接受 ED 与 Ed 两种算法标记，并忽略不认识的可信注释键", () => {
    for (const algorithm of ["ED", "Ed"]) {
      const trusted = makeComment("note:extra", `file:${REVOCATION_FILE_NAME}`);
      const sig = makeSignatureText(bytes, trusted, { algorithm });
      const verified = verifyRevocationSignature(testPubkeyText, bytes, sig);
      assert.deepEqual(verified, {
        keyNumber: testKey.keyId.toString("hex"),
        algorithm,
        file: REVOCATION_FILE_NAME,
        trusted,
      });
    }
  });

  it("严禁可信注释携带 version 字段，与自更新验签互相隔离", () => {
    const validRevokeSig = makeSignatureText(bytes, makeComment(`file:${REVOCATION_FILE_NAME}`));
    assert.doesNotThrow(() => verifyRevocationSignature(testPubkeyText, bytes, validRevokeSig));
    // 自更新验签要求恰好一个 version 字段，因此吊销列表签名放入任何更新清单都过不了自更新验签
    assert.throws(() => verifyTrustedComment(testPubkeyText, validRevokeSig), /恰好一个 version 字段，实际 0 个/);

    // 反过来，带 --app-version 签出的签名必须被吊销列表验签拒绝
    const withVersion = makeSignatureText(bytes, makeComment(`file:${REVOCATION_FILE_NAME}`, "version:1.0.0"));
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, withVersion), /严禁携带 version 字段/);
  });

  it("钉住 file 键唯一性：缺失、重复、或文件名不等于 revocations.json 一律拒绝", () => {
    const missing = makeSignatureText(bytes, makeComment("note:only"));
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, missing), /恰好一个 file 字段，实际 0 个/);

    for (const files of [
      [`file:${REVOCATION_FILE_NAME}`, `file:${REVOCATION_FILE_NAME}`],
      [`file:${REVOCATION_FILE_NAME}`, "file:other.json"],
      ["file:other.json", `file:${REVOCATION_FILE_NAME}`],
    ]) {
      const dup = makeSignatureText(bytes, makeComment(...files));
      assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, dup), /恰好一个 file 字段，实际 2 个/);
    }

    const wrong = makeSignatureText(bytes, makeComment("file:latest.json"));
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, wrong), /签名里的 file 是 latest\.json，应为 revocations\.json/);
  });

  it("篡改正文、篡改可信注释、密钥号不符、冒用私钥或超过大小上限一律拒绝", () => {
    const trusted = makeComment(`file:${REVOCATION_FILE_NAME}`);
    const sig = makeSignatureText(bytes, trusted);

    const tampered = Buffer.from(bytes);
    tampered[0] ^= 0x20;
    assert.throws(() => verifyRevocationSignature(testPubkeyText, tampered, sig), /正文签名验证失败/);

    const badComment = makeSignatureText(bytes, trusted, {
      trustedLine: `trusted comment: ${trusted}\textra:1`,
    });
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, badComment), /可信注释的签名验证失败/);

    const missingPrefix = makeSignatureText(bytes, trusted, { trustedLine: trusted });
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, missingPrefix), /签名第 3 行不是可信注释/);

    const wrongId = makeSignatureText(bytes, trusted, { keyId: otherKeyId() });
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, wrongId), /不是一对：私钥配错了/);

    const impostor = { ...keypair(), keyId: testKey.keyId };
    const impostorSig = makeSignatureText(bytes, trusted, { signer: impostor });
    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, impostorSig), /正文签名验证失败/);

    assert.throws(() => verifyRevocationSignature(testPubkeyText, bytes, "A".repeat(REVOCATION_SIGNATURE_MAX_BYTES + 1)), /超过上限/);
  });
});

describe("公网编号递增检查与三源读回核对", () => {
  function signedPair(serial) {
    const listBytes = listBytesOf(sampleList({ serial }));
    const sigText = makeSignatureText(listBytes, makeComment(`file:${REVOCATION_FILE_NAME}`));
    return { listBytes, sigText };
  }

  it("三处公网来源全是 404 时按首次发布放行编号 1", async () => {
    const { deps } = makeDeps(async () => mockResponse(404, "not found"));
    const result = await checkOnlineSerial(1, testPubkeyText, deps);
    assert.equal(result.onlineMaxSerial, null);
    assert.equal(result.results.every((item) => item.kind === "missing"), true);
  });

  it("三处任一可读时取最大已验签编号，待发编号必须严格大于最大值", async () => {
    const s2 = signedPair(2);
    const s4 = signedPair(4);
    const routes = new Map([
      [REVOCATION_SOURCES[0].url, () => mockResponse(200, s2.listBytes)],
      [REVOCATION_SOURCES[0].sigUrl, () => mockResponse(200, s2.sigText, { contentType: "text/plain" })],
      [REVOCATION_SOURCES[1].url, () => mockResponse(200, s4.listBytes)],
      [REVOCATION_SOURCES[1].sigUrl, () => mockResponse(200, s4.sigText, { contentType: "text/plain" })],
      [REVOCATION_SOURCES[2].url, () => mockResponse(404, "missing")],
    ]);
    const fetchImpl = async (url) => (routes.has(url) ? routes.get(url)() : mockResponse(404, "missing"));

    const ok = makeDeps(fetchImpl);
    const pass = await checkOnlineSerial(5, testPubkeyText, ok.deps);
    assert.equal(pass.onlineMaxSerial, 4);

    for (const staleSerial of [4, 3, 1]) {
      const bad = makeDeps(fetchImpl);
      await assert.rejects(() => checkOnlineSerial(staleSerial, testPubkeyText, bad.deps), /不大于公网现有最大编号 4/);
    }
  });

  it("单源临时故障时打警告并仍按其余已验签来源取最大编号；三源全不可验时拒绝跳过检查", async () => {
    const s3 = signedPair(3);
    const partialFetch = async (url) => {
      if (url === REVOCATION_SOURCES[0].url) return mockResponse(502, "bad gateway");
      if (url === REVOCATION_SOURCES[1].url) return mockResponse(200, s3.listBytes);
      if (url === REVOCATION_SOURCES[1].sigUrl) return mockResponse(200, s3.sigText, { contentType: "text/plain" });
      return mockResponse(404, "missing");
    };
    const partial = makeDeps(partialFetch);
    const result = await checkOnlineSerial(4, testPubkeyText, partial.deps);
    assert.equal(result.onlineMaxSerial, 3);
    assert.ok(partial.stderr.some((line) => line.includes("::warning::") && line.includes("hk")));

    const allFail = makeDeps(async (url) => (url === REVOCATION_SOURCES[0].url ? mockResponse(503, "down") : mockResponse(404, "missing")));
    await assert.rejects(() => checkOnlineSerial(1, testPubkeyText, allFail.deps), /不能跳过编号递增检查/);

    const badSig = makeDeps(async (url) => {
      if (url === REVOCATION_SOURCES[0].url) return mockResponse(200, s3.listBytes);
      if (url === REVOCATION_SOURCES[0].sigUrl) return mockResponse(200, "not-valid-sig");
      return mockResponse(404, "missing");
    });
    await assert.rejects(() => checkOnlineSerial(1, testPubkeyText, badSig.deps), /不能跳过编号递增检查/);
  });

  it("verifyReadback 核对三源逐字节一致、验签通过与香港主源 Content-Type，并支持重试与 --only", async () => {
    const pair = signedPair(6);
    let hkCalls = 0;
    const routes = new Map([
      [
        REVOCATION_SOURCES[0].url,
        () => {
          hkCalls += 1;
          return hkCalls === 1 ? mockResponse(503, "warming up") : mockResponse(200, pair.listBytes, { contentType: "application/json; charset=utf-8" });
        },
      ],
      [REVOCATION_SOURCES[0].sigUrl, () => mockResponse(200, pair.sigText, { contentType: "text/plain" })],
      [REVOCATION_SOURCES[1].url, () => mockResponse(200, pair.listBytes, { contentType: "application/octet-stream" })],
      [REVOCATION_SOURCES[1].sigUrl, () => mockResponse(200, pair.sigText, { contentType: "text/plain" })],
      [REVOCATION_SOURCES[2].url, () => mockResponse(200, pair.listBytes, { contentType: "application/octet-stream" })],
      [REVOCATION_SOURCES[2].sigUrl, () => mockResponse(200, pair.sigText, { contentType: "text/plain" })],
    ]);

    const ok = makeDeps(async (url) => routes.get(url)());
    const summary = await verifyReadback(testPubkeyText, pair.listBytes, pair.sigText, ok.deps, { attempts: 3, delayMs: 0 });
    assert.deepEqual(
      summary.map((item) => item.name),
      ["hk", "cn", "github"],
    );
    assert.equal(hkCalls, 2);

    // 香港主源 Content-Type 不是 application/json 时拒收
    const wrongMime = makeDeps(async (url) =>
      url === REVOCATION_SOURCES[0].url
        ? mockResponse(200, pair.listBytes, { contentType: "text/html" })
        : mockResponse(200, pair.sigText, { contentType: "text/plain" }),
    );
    await assert.rejects(
      () => verifyReadback(testPubkeyText, pair.listBytes, pair.sigText, wrongMime.deps, { only: ["hk"], attempts: 2, delayMs: 0 }),
      /Content-Type/,
    );

    // 任一源返回旧字节时拒收
    const stale = signedPair(5);
    const mismatch = makeDeps(async (url) =>
      url === REVOCATION_SOURCES[1].url
        ? mockResponse(200, stale.listBytes)
        : mockResponse(200, pair.sigText, { contentType: "text/plain" }),
    );
    await assert.rejects(
      () => verifyReadback(testPubkeyText, pair.listBytes, pair.sigText, mismatch.deps, { only: ["cn"], attempts: 2, delayMs: 0 }),
      /列表 sha256 是/,
    );
  });
});

describe("命令行入口与辅助子命令", () => {
  const runCli = (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });

  it("validate --offline、build、verify、bundle 与 cli-version 端到端通过", () => {
    const val = runCli("validate", "--offline", INITIAL_LIST_PATH);
    assert.equal(val.status, 0, val.stderr);
    assert.match(val.stdout, /编号 1/);

    const builtPath = join(root, "revocations.json");
    const built = runCli("build", INITIAL_LIST_PATH, builtPath);
    assert.equal(built.status, 0, built.stderr);

    const listBytes = readFileSync(builtPath);
    const pubPath = join(root, "test.pub");
    const sigPath = join(root, "revocations.json.sig");
    const sigText = makeSignatureText(listBytes, makeComment(`file:${REVOCATION_FILE_NAME}`));
    writeFileSync(pubPath, testPubkeyText, "utf8");
    writeFileSync(sigPath, sigText, "utf8");

    const ver = runCli("verify", pubPath, builtPath, sigPath);
    assert.equal(ver.status, 0, ver.stderr);
    assert.match(ver.stdout, /签名有效：密钥号/);

    const bundlePath = join(root, "bundle.json");
    const bundled = runCli("bundle", builtPath, sigPath, bundlePath);
    assert.equal(bundled.status, 0, bundled.stderr);
    const parsedBundle = JSON.parse(readFileSync(bundlePath, "utf8"));
    assert.equal(Buffer.from(parsedBundle.list_base64, "base64").equals(listBytes), true);
    assert.equal(Buffer.from(parsedBundle.signature_base64, "base64").toString("utf8"), sigText);
    assert.equal(buildHkBundle(listBytes, sigText), readFileSync(bundlePath, "utf8"));

    // cli-version 读出的版本能直接喂给 locked-cli.mjs 拿到两条 sha512 integrity
    const cliVer = runCli("cli-version", LOCK_PATH);
    assert.equal(cliVer.status, 0, cliVer.stderr);
    const version = cliVer.stdout.trim();
    assert.equal(version, lockedCliVersion(readFileSync(LOCK_PATH, "utf8")));
    const integrities = lockedCliIntegrities(readFileSync(LOCK_PATH, "utf8"), version);
    assert.equal(integrities.length, 2);
  });

  it("cn-target 与 endpoints 输出与冻结常量一致", () => {
    const cn = runCli("cn-target");
    assert.equal(cn.status, 0, cn.stderr);
    assert.equal(
      cn.stdout,
      `${REVOCATION_CN_TARGET.bucket}\t${REVOCATION_CN_TARGET.endpoint}\t${REVOCATION_CN_TARGET.region}\t${REVOCATION_CN_TARGET.listKey}\t${REVOCATION_CN_TARGET.sigKey}\n`,
    );

    const ep = runCli("endpoints");
    assert.equal(ep.status, 0, ep.stderr);
    assert.equal(
      ep.stdout,
      REVOCATION_SOURCES.map((source) => `${source.name}\t${source.url}\t${source.sigUrl}\n`).join(""),
    );
  });

  it("非法子命令或参数错误时退出 2 并提示用法", async () => {
    const res = runCli("unknown-cmd");
    assert.equal(res.status, 2);
    assert.match(res.stderr, /用法：/);

    const { deps, stderr } = makeDeps(async () => mockResponse(404, ""));
    const code = await main(["verify", "only-one"], deps);
    assert.equal(code, 2);
    assert.ok(stderr.some((line) => line.includes("用法：")));
  });
});

describe("吊销列表发布工作流与客户端契约", () => {
  it("REVOCATION_ENDPOINTS 三地址与客户端 app/src-tauri/src/revocation.rs 逐字一致，且发布公钥密钥号一致", () => {
    assert.equal(REVOCATION_ENDPOINTS.length, 3);
    const compactRs = REVOCATION_RS.replace(/\s+/g, "");
    const expectedArray = `assert_eq!(REVOCATION_ENDPOINTS,[${REVOCATION_ENDPOINTS.map((url) => `"${url}"`).join(",")},]);`;
    assert.ok(
      compactRs.includes(expectedArray),
      "app/src-tauri/src/revocation.rs 里的 REVOCATION_ENDPOINTS 断言与脚本中的三地址不一致，两边必须同时核对",
    );
    assert.ok(
      compactRs.includes(`constRELEASE_KEY_NUMBER:&str="${RELEASE_KEY_NUMBER}";`),
      "app/src-tauri/src/revocation.rs 里的 RELEASE_KEY_NUMBER 与脚本不一致",
    );

    // 校验 CN 桶目标与 GitHub 固定 tag 与三地址对应关系
    assert.equal(
      `https://${REVOCATION_CN_TARGET.bucket}.oss-cn-hangzhou.aliyuncs.com/${REVOCATION_CN_TARGET.listKey}`,
      REVOCATION_ENDPOINTS[1],
    );
    assert.equal(
      `https://${REVOCATION_CN_TARGET.bucket}.oss-cn-hangzhou.aliyuncs.com/${REVOCATION_CN_TARGET.sigKey}`,
      `${REVOCATION_ENDPOINTS[1]}.sig`,
    );
    assert.ok(
      REVOCATION_ENDPOINTS[2].endsWith(`/releases/download/${REVOCATION_RELEASE_TAG}/${REVOCATION_FILE_NAME}`),
      "GitHub 分发地址必须指向固定 tag revocations",
    );
  });

  it("工作流 YAML 结构行严格符合受控子集：无锚点、别名、合并键、引号键、转义与白名单外 flow 集合", () => {
    assert.deepEqual(PARSED.problems, []);
  });

  it("顶层键受控：仅手动触发 workflow_dispatch、不设工作流级 env、默认无权限、串行不取消、shell 仅顶层 bash", () => {
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.indent === 0)
        .map((line) => line.key),
      ["name", "on", "concurrency", "permissions", "defaults", "jobs"],
    );
    assert.ok(
      structure(LINES).some((line) => line.indent === 0 && line.raw === "permissions: {}"),
      "顶层必须声明 permissions: {}",
    );
    assert.deepEqual(blockOf(LINES, 0, "defaults"), ["run:", "shell: bash"]);
    assert.deepEqual(
      structure(LINES)
        .filter((line) => line.key !== null && ["shell", "defaults"].includes(line.key.toLowerCase()))
        .map((line) => line.raw),
      ["defaults:", "    shell: bash"],
    );

    // 触发器只有 workflow_dispatch，不能混入 push / pull_request / tag
    const onBlock = blockOf(LINES, 0, "on");
    assert.equal(onBlock[0], "workflow_dispatch:");
    assert.ok(!onBlock.some((line) => /^(?:push|pull_request|pull_request_target|release|schedule):/.test(line)));

    assert.deepEqual(blockOf(LINES, 0, "concurrency"), ["group: revocations-publish", "cancel-in-progress: false"]);

    const inJobs = new Set(jobNames(LINES).flatMap((name) => jobLines(LINES, name)));
    const outside = LINES.filter((line) => !inJobs.has(line));
    assert.deepEqual(secretsIn(exposedOf(outside)), { names: [], other: [] });
  });

  it("作业划分与凭据严格隔离：私钥只在 release-signing 环境的 sign 作业中出现", () => {
    assert.deepEqual(jobNames(LINES), ["validate", "sign", "publish-cn", "publish-github", "publish-hk", "verify-all"]);

    // validate 与 verify-all 不挂环境、不碰任何机密与仓库令牌
    for (const name of ["validate", "verify-all"]) {
      const keys = jobKeys(LINES, name);
      assert.ok(!keys.some((line) => line.startsWith("environment:")), `${name} 不应声明环境`);
      assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, name))), { names: [], other: [] });
      assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, name))), []);
      assert.deepEqual(jobBlock(LINES, name, "permissions"), ["contents: read"]);
    }

    // sign 挂 release-signing，只拿 RELEASE_UPDATER_PRIVATE_KEY，没有任何写权限或发布凭据
    const signKeys = jobKeys(LINES, "sign");
    assert.ok(signKeys.includes("environment: release-signing"), "sign 必须挂 release-signing 环境");
    assert.ok(signKeys.includes("runs-on: ubuntu-24.04"), "sign 必须在一次性托管机运行");
    assert.deepEqual(jobBlock(LINES, "sign", "permissions"), ["contents: read"]);
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, "sign"))), { names: ["RELEASE_UPDATER_PRIVATE_KEY"], other: [] });
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, "sign"))), [], "sign 不应引用仓库令牌");
    const signCode = job(LINES, "sign");
    for (const prefix of ["OSS_", "R2_", "HK_"]) {
      assert.deepEqual(
        signCode.filter((line) => line.toUpperCase().includes(prefix)),
        [],
        `sign 作业里出现了 ${prefix} 凭据引用`,
      );
    }

    // 三个发布作业各自只拿自己渠道的凭据，绝不触碰 RELEASE_UPDATER_PRIVATE_KEY
    assert.ok(jobKeys(LINES, "publish-cn").includes("environment: revocations-cn"));
    assert.deepEqual(jobBlock(LINES, "publish-cn", "permissions"), ["contents: read"]);
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, "publish-cn"))), {
      names: ["OSS_CN_ACCESS_KEY_ID", "OSS_CN_ACCESS_KEY_SECRET"],
      other: [],
    });
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, "publish-cn"))), []);

    assert.ok(!jobKeys(LINES, "publish-github").some((line) => line.startsWith("environment:")));
    assert.deepEqual(jobBlock(LINES, "publish-github", "permissions"), ["contents: write"]);
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, "publish-github"))), { names: [], other: [] });

    assert.ok(jobKeys(LINES, "publish-hk").includes("environment: revocations-hk"));
    assert.deepEqual(jobBlock(LINES, "publish-hk", "permissions"), ["contents: read"]);
    assert.deepEqual(secretsIn(exposedOf(jobLines(LINES, "publish-hk"))), { names: ["HK_REVOCATIONS_SSH_KEY"], other: [] });
    assert.deepEqual(tokenRefs(exposedOf(jobLines(LINES, "publish-hk"))), []);
  });

  it("sign 作业严格稀疏检出、按锁文件取签名 CLI、签名命令严禁带 --app-version 且签完立即回验", () => {
    const signLines = jobLines(LINES, "sign");
    const sparseAt = signLines.findIndex((line) => line.kind === "structure" && line.key === "sparse-checkout");
    assert.notEqual(sparseAt, -1, "sign 必须使用 sparse-checkout");
    assert.equal(signLines[sparseAt].valueKind, "block");
    const sparse = [];
    for (const line of signLines.slice(sparseAt + 1)) {
      if (line.kind !== "content") break;
      if (line.raw.trim() !== "") sparse.push(line.raw.trim());
    }
    assert.deepEqual(sparse, [
      "/.github/release-updater.pub",
      "/.github/scripts/locked-cli.mjs",
      "/.github/scripts/revocations.mjs",
      "/app/pnpm-lock.yaml",
    ]);

    const signCode = job(LINES, "sign");
    assert.ok(signCode.includes("sparse-checkout-cone-mode: false"), "sign 的 sparse-checkout 必须关闭 cone 模式");
    assert.deepEqual(
      signCode.filter((line) => /\b(?:npm|npx|pnpm|yarn)\s/.test(line)),
      [],
      "sign 作业里禁止运行包管理器",
    );
    assert.deepEqual(
      signCode.filter((line) => /\bnode\s+-(?:\s|$)/.test(line)),
      [],
      "sign 作业里禁止从标准输入跑内联 node 脚本",
    );

    const cliStep = steps(LINES, "sign").find((step) => stepKeys(step).includes("id: cli"));
    assert.notEqual(cliStep, undefined, "sign 作业里找不到按锁文件取签名 CLI 的步骤");
    const cliScript = codeOf(cliStep.filter((line) => line.kind === "content"));
    assert.equal(cliScript[0], 'node .github/scripts/locked-cli.mjs app/pnpm-lock.yaml "$CLI_VERSION" > "$RUNNER_TEMP/tauri-cli.tsv"');

    // 签名行必须恰好一条、显式传 --password ''，并且全工作流任何执行行都严禁出现 --app-version
    assert.deepEqual(
      CODE.filter((line) => line.includes("--app-version")),
      [],
      "吊销列表发布工作流严禁出现 --app-version",
    );
    const signingLines = signCode.filter((line) => line.includes("signer sign"));
    assert.deepEqual(signingLines, ["node \"$TAURI_CLI\" signer sign --password '' \"$LIST\""]);

    assert.ok(
      signCode.includes('run: node .github/scripts/revocations.mjs verify .github/release-updater.pub "$LIST" "$LIST.sig"'),
      "sign 作业签完后必须立即按发布公钥回验签名",
    );
  });

  it("三个发布作业在推送前均再次验签，发布后各自读回，且 verify-all 在三源全完成后统一读回", () => {
    const verifyLine = 'node .github/scripts/revocations.mjs verify .github/release-updater.pub "$LIST" "$SIG"';
    for (const [name, only] of [
      ["publish-cn", "cn"],
      ["publish-github", "github"],
      ["publish-hk", "hk"],
    ]) {
      const code = job(LINES, name);
      assert.ok(code.includes(verifyLine), `${name} 推送前必须再次按发布公钥验签`);
      assert.ok(
        code.includes(`run: node .github/scripts/revocations.mjs readback --only ${only} .github/release-updater.pub "$LIST" "$SIG"`),
        `${name} 推送后必须从公网读回 ${only}`,
      );
    }
    assert.ok(
      job(LINES, "publish-hk").includes('known_hosts=".github/petalfall-hk.known_hosts"'),
      "publish-hk 必须钉住香港机主机公钥 .github/petalfall-hk.known_hosts",
    );
    assert.ok(
      job(LINES, "publish-github").some((line) => line.includes("gh release upload revocations") || line.includes("gh release create revocations")),
      "publish-github 必须使用固定 tag revocations",
    );
    const github = job(LINES, "publish-github");
    const create = github.indexOf('gh release create revocations "$SIG" "$LIST" \\');
    assert.notEqual(create, -1, "publish-github 里找不到新建 Release 的命令");
    assert.deepEqual(
      github.slice(create + 1, create + 3),
      ["--prerelease \\", "--latest=false \\"],
      "吊销列表的 Release 必须标成预发布、不占 Latest，否则会当成正式版出现在主页资讯里",
    );
    assert.ok(
      jobKeys(LINES, "verify-all").includes("needs: [validate, sign, publish-cn, publish-github, publish-hk]"),
      "verify-all 必须等待全部三个发布作业完成",
    );
    assert.ok(
      job(LINES, "verify-all").includes('node .github/scripts/revocations.mjs readback .github/release-updater.pub "$LIST" "$SIG"'),
      "verify-all 必须执行全量三源公网读回核对",
    );
  });
});
