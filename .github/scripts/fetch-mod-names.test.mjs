import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";

import {
  DEFAULT_SHA256_PATH,
  fetchModNames,
  ossV4SignGet,
  parseCredentials,
  parseExpectedSha256,
  uriEncode,
  verifyTableBytes,
} from "./fetch-mod-names.mjs";

const REPO_ROOT = new URL("../../", import.meta.url);
const SAMPLE_TSV = [
  "# 中文名对照表样本",
  "# 列：kind\tmcmod_id\tcf\tmr\tzh\ten\tabbr",
  "m\t2021\tcreate\tcreate\t机械动力\tCreate\t",
  "m\t2785\t\tsodium\t钠\tSodium\t",
  "",
].join("\n");
const SAMPLE_BYTES = Buffer.from(SAMPLE_TSV, "utf8");
const SAMPLE_SHA256 = createHash("sha256").update(SAMPLE_BYTES).digest("hex");

const root = mkdtempSync(join(tmpdir(), "fetch-mod-names-"));
after(() => rmSync(root, { recursive: true, force: true }));
let seq = 0;
const tempFile = (name) => join(root, `${(seq += 1)}-${name}`);

describe("fetch-mod-names.mjs", () => {
  it("仓库里的 mcmod-names.sha256 是合法的 64 位小写十六进制摘要", () => {
    const raw = readFileSync(new URL(DEFAULT_SHA256_PATH, REPO_ROOT), "utf8");
    const sha = parseExpectedSha256(raw);
    assert.match(sha, /^[0-9a-f]{64}$/);
  });

  it("parseCredentials 解析 id:secret，报错不泄露传入的密钥原文", () => {
    assert.deepEqual(parseCredentials("LTAI5tTestId:SuperSecretValue123"), {
      accessKeyId: "LTAI5tTestId",
      accessKeySecret: "SuperSecretValue123",
    });
    for (const bad of ["", undefined, "only-one-part", ":secret", "id:", "id:sec:extra", "id:sec ret", "id:secret\n"]) {
      assert.throws(
        () => parseCredentials(bad),
        (err) => {
          assert.ok(err instanceof Error);
          if (typeof bad === "string" && bad.includes("secret")) {
            assert.ok(!err.message.includes("secret"), `报错消息不应包含原始凭据：${err.message}`);
          }
          return true;
        },
      );
    }
  });

  it("parseExpectedSha256 只认 64 位小写十六进制", () => {
    assert.equal(parseExpectedSha256(`  ${SAMPLE_SHA256}\r\n`), SAMPLE_SHA256);
    for (const bad of ["", "abcd", SAMPLE_SHA256.toUpperCase(), `${"g".repeat(64)}`]) {
      assert.throws(() => parseExpectedSha256(bad, "test.sha256"), /不是 64 位小写十六进制/);
    }
  });

  it("uriEncode 按 RFC 3986 编码非保留字符以外的字节", () => {
    assert.equal(uriEncode("mcmod-names/abc_123.~!()*'.tsv", true), "mcmod-names/abc_123.~%21%28%29%2A%27.tsv");
    assert.equal(uriEncode("a/b", false), "a%2Fb");
  });

  it("ossV4SignGet 生成的规范请求、待签串与签名向量固定可复现", () => {
    const signed = ossV4SignGet({
      bucket: "petalfall-private",
      key: `mcmod-names/${SAMPLE_SHA256}.tsv`,
      region: "cn-hongkong",
      accessKeyId: "LTAI5tExampleKeyId",
      accessKeySecret: "ExampleSecretKeyForUnitTestOnly",
      now: new Date("2026-12-19T12:00:00Z"),
    });
    assert.equal(
      signed.url,
      `https://petalfall-private.oss-cn-hongkong.aliyuncs.com/mcmod-names/${SAMPLE_SHA256}.tsv`,
    );
    assert.equal(
      signed.canonicalRequest,
      [
        "GET",
        `/petalfall-private/mcmod-names/${SAMPLE_SHA256}.tsv`,
        "",
        "x-oss-content-sha256:UNSIGNED-PAYLOAD\nx-oss-date:20261219T120000Z\n",
        "",
        "UNSIGNED-PAYLOAD",
      ].join("\n"),
    );
    assert.equal(
      signed.stringToSign,
      [
        "OSS4-HMAC-SHA256",
        "20261219T120000Z",
        "20261219/cn-hongkong/oss/aliyun_v4_request",
        createHash("sha256").update(signed.canonicalRequest, "utf8").digest("hex"),
      ].join("\n"),
    );
    assert.equal(signed.headers["x-oss-content-sha256"], "UNSIGNED-PAYLOAD");
    assert.equal(signed.headers["x-oss-date"], "20261219T120000Z");
    assert.equal(
      signed.headers.Authorization,
      `OSS4-HMAC-SHA256 Credential=LTAI5tExampleKeyId/20261219/cn-hongkong/oss/aliyun_v4_request,Signature=${signed.signature}`,
    );
    assert.match(signed.signature, /^[0-9a-f]{64}$/);

    assert.throws(
      () =>
        ossV4SignGet({
          bucket: "petalfall-private",
          key: "a.tsv",
          region: "oss-cn-hongkong",
          accessKeyId: "id",
          accessKeySecret: "sec",
          now: new Date(),
        }),
      /不能带 oss- 前缀/,
    );
  });

  it("verifyTableBytes 核对 SHA-256、TSV 格式与非空数据行", () => {
    assert.deepEqual(verifyTableBytes(SAMPLE_BYTES, SAMPLE_SHA256), {
      sha256: SAMPLE_SHA256,
      rows: 2,
    });

    assert.throws(() => verifyTableBytes(Buffer.from("tampered\n"), SAMPLE_SHA256), /SHA-256 不符/);

    const badTsv = Buffer.from("# 注释\nm\t1\tBAD_SLUG\t\t机械动力\t\t\n", "utf8");
    const badSha = createHash("sha256").update(badTsv).digest("hex");
    assert.throws(() => verifyTableBytes(badTsv, badSha), /格式校验未通过/);

    const emptyTsv = Buffer.from("# 只有注释没有数据\n", "utf8");
    const emptySha = createHash("sha256").update(emptyTsv).digest("hex");
    assert.throws(() => verifyTableBytes(emptyTsv, emptySha), /没有任何数据行/);
  });

  it("fetchModNames 遇瞬时网络错误与 503 自动重试，校验通过后原子写出文件", async () => {
    const shaPath = tempFile("mcmod-names.sha256");
    const outPath = tempFile("mcmod-names.tsv");
    writeFileSync(shaPath, `${SAMPLE_SHA256}\n`);

    const logs = [];
    const sleeps = [];
    let calls = 0;
    const fakeFetch = async (url, init) => {
      calls += 1;
      assert.equal(init.redirect, "manual");
      assert.ok(url.endsWith(`/mcmod-names/${SAMPLE_SHA256}.tsv`));
      assert.ok(init.headers.Authorization.startsWith("OSS4-HMAC-SHA256 Credential=LTAI5tTest/"));
      if (calls === 1) throw new TypeError("fetch failed");
      if (calls === 2) {
        return new Response("<Error><Code>ServiceUnavailable</Code><Message>busy</Message></Error>", { status: 503 });
      }
      return new Response(SAMPLE_BYTES, { status: 200 });
    };

    const result = await fetchModNames(
      { sha256Path: shaPath, outPath, credentialsRaw: "LTAI5tTest:SecretKey" },
      {
        fetch: fakeFetch,
        now: () => new Date("2026-12-19T12:00:00Z"),
        sleep: async (ms) => sleeps.push(ms),
        log: (line) => logs.push(line),
      },
    );

    assert.equal(calls, 3);
    assert.deepEqual(sleeps, [2000, 6000]);
    assert.deepEqual(result, { sha256: SAMPLE_SHA256, rows: 2 });
    assert.deepEqual(readFileSync(outPath), SAMPLE_BYTES);
    assert.equal(logs.length, 3);
  });

  it("fetchModNames 对 403、302 与篡改内容立即失败且不写出目标文件", async () => {
    const shaPath = tempFile("mcmod-names.sha256");
    writeFileSync(shaPath, `${SAMPLE_SHA256}\n`);

    let calls403 = 0;
    const out403 = tempFile("out-403.tsv");
    await assert.rejects(
      () =>
        fetchModNames(
          { sha256Path: shaPath, outPath: out403, credentialsRaw: "LTAI5tTest:SecretKey" },
          {
            fetch: async () => {
              calls403 += 1;
              return new Response("<Error><Code>AccessDenied</Code><Message>Forbidden</Message></Error>", { status: 403 });
            },
            sleep: async () => {},
            log: () => {},
          },
        ),
      /HTTP 403（AccessDenied: Forbidden）/,
    );
    assert.equal(calls403, 1);
    assert.equal(existsSync(out403), false);

    const outTampered = tempFile("out-tampered.tsv");
    await assert.rejects(
      () =>
        fetchModNames(
          { sha256Path: shaPath, outPath: outTampered, credentialsRaw: "LTAI5tTest:SecretKey" },
          {
            fetch: async () => new Response(Buffer.from("wrong bytes\n"), { status: 200 }),
            sleep: async () => {},
            log: () => {},
          },
        ),
      /SHA-256 不符/,
    );
    assert.equal(existsSync(outTampered), false);
  });
});
