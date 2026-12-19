import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import {
  END_AFTER_MISSES,
  MAX_ATTEMPTS,
  MIN_REQUEST_INTERVAL_MS,
  SITE,
  USER_AGENT,
  buildTable,
  cleanText,
  createLineBudget,
  decodeTarget,
  extractSlug,
  parseEntryPage,
  parseRaw,
  parseRobots,
  robotsAllows,
  runCrawl,
  validateTsv,
} from "./mod-names.mjs";

const SCRIPT = fileURLToPath(new URL("./mod-names.mjs", import.meta.url));

const root = mkdtempSync(join(tmpdir(), "mod-names-"));
after(() => rmSync(root, { recursive: true, force: true }));
let fileCount = 0;
const tempPath = (name) => join(root, `${(fileCount += 1)}-${name}`);

const run = (...args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });
const b64 = (text) => Buffer.from(text, "utf8").toString("base64");
const targetHref = (url) => `//link.mcmod.cn/target/${b64(url)}`;

// 照条目页的结构手写：标题区里先是状态徽章（套着两层 div），再是缩写、中文名、英文名；外链在「相关链接」列表里
function entryHtml({ abbr, zh, en, hrefs = [], body = "" }) {
  const title = [
    '<div class="class-title">',
    '<div class="class-official-group"><div class="class-status status-1">活跃</div><div class="class-source source-1">开源</div></div>',
    abbr === undefined ? "" : `<span class="short-name">${abbr}</span>`,
    zh === undefined ? "" : `<h3>${zh}</h3>`,
    en === undefined ? "" : `<h4>${en}</h4>`,
    "</div>",
  ].join("");
  const items = hrefs.map((href) => `<li><a data-toggle="tooltip" target="_blank" href="${href}"><svg></svg></a><span class="name">链接</span></li>`);
  return [
    `<html><head><title>${zh} - MC百科|最大的Minecraft中文MOD百科</title></head><body>`,
    `<div class="class-text">${title}<div class="class-text-top">`,
    `<div class="common-link-frame common-link-frame-style-3"><div class="title">相关链接:</div><div class="list">`,
    `<ul class="common-link-icon-frame common-link-icon-frame-style-3">${items.join("")}</ul></div></div>`,
    `</div>${body}</div></body></html>`,
  ].join("");
}

const NOTICE_PAGE = "<html><head><title>提示 - MC百科|最大的Minecraft中文MOD百科</title></head><body><p>条目不存在</p></body></html>";

describe("parseEntryPage", () => {
  it("从标题区取缩写、中文名与英文名，状态徽章里套的 div 不打断配对；文字只去标签，实体留给 build", () => {
    const page = parseEntryPage(entryHtml({ abbr: "[AE2]", zh: "应用<b>能源</b> 2", en: "Applied Energistics 2 &amp; More" }));
    assert.equal(page.status, "ok");
    assert.equal(page.zh, "应用能源 2");
    assert.equal(page.en, "Applied Energistics 2 &amp; More");
    assert.equal(page.abbr, "[AE2]");
  });

  it("没有缩写、没有英文名时为空串", () => {
    const page = parseEntryPage(entryHtml({ zh: "格雷科技：新视野" }));
    assert.deepEqual([page.status, page.zh, page.en, page.abbr], ["ok", "格雷科技：新视野", "", ""]);
  });

  it("只收相关链接列表里指向两个平台的外链，按页面顺序；列表之外的站外链接不收", () => {
    const hrefs = [
      targetHref("https://createmod.net/"),
      targetHref("http://www.curseforge.com/minecraft/mc-mods/create"),
      targetHref("https://modrinth.com/mod/create"),
      targetHref("https://github.com/Creators-of-Create/Create"),
      targetHref("https://www.curseforge.com/minecraft/mc-mods/create-fabric"),
    ];
    const body = `<p>依赖 <a href="${targetHref("https://www.curseforge.com/minecraft/mc-mods/flywheel")}">Flywheel</a></p>`;
    const page = parseEntryPage(entryHtml({ zh: "机械动力", en: "Create", hrefs, body }));
    assert.deepEqual(page.links, [
      "http://www.curseforge.com/minecraft/mc-mods/create",
      "https://modrinth.com/mod/create",
      "https://www.curseforge.com/minecraft/mc-mods/create-fabric",
    ]);
    assert.equal(page.undecodable, undefined);
  });

  it("解不开的外链原样记进 undecodable", () => {
    const page = parseEntryPage(entryHtml({ zh: "机械动力", hrefs: ["//link.mcmod.cn/target/not*base64", targetHref("https://modrinth.com/mod/create")] }));
    assert.deepEqual(page.links, ["https://modrinth.com/mod/create"]);
    assert.deepEqual(page.undecodable, ["not*base64"]);
  });

  it("MC 百科的页面但没有标题区、或标题区里名字都空，记为 empty", () => {
    assert.deepEqual(parseEntryPage(NOTICE_PAGE), { status: "empty" });
    assert.deepEqual(parseEntryPage(entryHtml({ zh: " ", en: "" })), { status: "empty" });
  });

  it("不是 MC 百科的页面、标题区没闭合，都是 unrecognized", () => {
    assert.deepEqual(parseEntryPage("<html><head><title>Just a moment...</title></head></html>"), { status: "unrecognized" });
    assert.deepEqual(parseEntryPage('<title>MC百科</title><div class="class-title"><h3>机械动力</h3>'), { status: "unrecognized" });
  });
});

describe("decodeTarget", () => {
  it("带补位与不带补位的 base64 都能解", () => {
    assert.equal(decodeTarget("aHR0cHM6Ly9tb2RyaW50aC5jb20vbW9kL2NyZWF0ZQ=="), "https://modrinth.com/mod/create");
    assert.equal(decodeTarget("aHR0cHM6Ly9tb2RyaW50aC5jb20vbW9kL2NyZWF0ZQ"), "https://modrinth.com/mod/create");
  });

  it("@ 隔开地址与查询串，两段各自解码后用 ? 接上", () => {
    assert.equal(decodeTarget(`${b64("https://www.youtube.com/watch")}@${b64("v=abc")}`.replaceAll("=", "")), "https://www.youtube.com/watch?v=abc");
  });

  it("有 base64 以外的字符、长度不可能、解出来不是 UTF-8 时为 null", () => {
    assert.equal(decodeTarget("aHR0c*M6"), null);
    assert.equal(decodeTarget("aHR0c"), null);
    assert.equal(decodeTarget(""), null);
    assert.equal(decodeTarget(`${b64("https://a.com/")}@`), null);
    assert.equal(decodeTarget(Buffer.from([0xff, 0xfe, 0xfd]).toString("base64")), null);
  });
});

describe("extractSlug", () => {
  const cases = [
    ["m", "http://www.curseforge.com/minecraft/mc-mods/create", { platform: "cf", slug: "create" }],
    ["m", "https://www.curseforge.com/minecraft/mc-mods/create/files/4835191", { platform: "cf", slug: "create" }],
    ["m", "https://legacy.curseforge.com/minecraft/data-packs/terralith-pack", { platform: "cf", slug: "terralith-pack" }],
    ["m", "https://minecraft.curseforge.com/projects/jei", { platform: "cf", slug: "jei" }],
    ["p", "https://www.curseforge.com/minecraft/modpacks/gt-new-horizons", { platform: "cf", slug: "gt-new-horizons" }],
    ["m", "https://modrinth.com/mod/create", { platform: "mr", slug: "create" }],
    ["m", "https://modrinth.com/mod/LNytGWDc/versions", { platform: "mr", slug: "LNytGWDc" }],
    ["m", "https://www.modrinth.com/project/P7dR8mSH", { platform: "mr", slug: "P7dR8mSH" }],
    ["p", "https://modrinth.com/modpack/fabulously-optimized", { platform: "mr", slug: "fabulously-optimized" }],
    ["m", "https://github.com/someone/curseforge.com", null],
    ["m", "https://www.mcmod.cn/class/2021.html", null],
  ];
  for (const [kind, url, expected] of cases) {
    it(`${kind} ${url}`, () => assert.deepEqual(extractSlug(url, kind), expected));
  }

  const rejected = [
    ["m", "https://www.curseforge.com/minecraft/mc-mods/Create", "cf", "slug 不合格式"],
    ["m", "https://www.curseforge.com/minecraft/mc-mods/-create", "cf", "slug 不合格式"],
    ["m", "https://www.curseforge.com/projects/238222", "cf", "是项目号，不是 slug"],
    ["m", "https://www.curseforge.com/minecraft/modpacks/gt-new-horizons", "cf", "分区 modpacks 与模组对不上"],
    ["p", "https://www.curseforge.com/minecraft/mc-mods/create", "cf", "分区 mc-mods 与整合包对不上"],
    ["m", "https://www.curseforge.com/members/someone", "cf", "认不出的 CurseForge 地址"],
    ["m", "https://modrinth.com/mod/create+fabric", "mr", "slug 不合格式"],
    ["m", `https://modrinth.com/mod/${"a".repeat(65)}`, "mr", "slug 不合格式"],
    ["m", "https://modrinth.com/modpack/fabulously-optimized", "mr", "类型 modpack 与模组对不上"],
    ["p", "https://modrinth.com/mod/create", "mr", "类型 mod 与整合包对不上"],
    ["m", "https://modrinth.com/", "mr", "认不出的 Modrinth 地址"],
    ["m", "modrinth.com/mod/create", "mr", "地址解析不了"],
  ];
  for (const [kind, url, platform, error] of rejected) {
    it(`${kind} ${url} 不收：${error}`, () => assert.deepEqual(extractSlug(url, kind), { platform, error }));
  }
});

describe("cleanText", () => {
  it("去零宽字符", () => {
    assert.equal(cleanText("机​械‌动‍力⁠﻿­"), "机械动力");
  });

  it("解 &amp; &lt; &gt;，一趟解完不会二次解码；引号的实体一并解开", () => {
    assert.equal(cleanText("A &amp; B &lt;C&gt;"), "A & B <C>");
    assert.equal(cleanText("&amp;lt;b&amp;gt;"), "&lt;b&gt;");
    assert.equal(cleanText("Pam&#039;s &quot;Harvest&quot;"), 'Pam\'s "Harvest"');
  });

  it("全角括号改半角，括号前补空格；已有空格不重复补，开头的括号前不补", () => {
    assert.equal(cleanText("机械动力（Create）"), "机械动力 (Create)");
    assert.equal(cleanText("机械动力(Create)"), "机械动力 (Create)");
    assert.equal(cleanText("机械动力 （Create）"), "机械动力 (Create)");
    assert.equal(cleanText("（旧版）机械动力"), "(旧版)机械动力");
  });

  it("去掉 emoji，连同组合序列、旗帜、肤色修饰、变体选择符与键帽", () => {
    assert.equal(cleanText("机械动力\u{1F682}"), "机械动力");
    assert.equal(cleanText("家\u{1F468}‍\u{1F469}‍\u{1F467}园"), "家园");
    assert.equal(cleanText("\u{1F1E8}\u{1F1F3}整合包"), "整合包");
    assert.equal(cleanText("赞\u{1F44D}\u{1F3FD}"), "赞");
    assert.equal(cleanText("心❤️"), "心");
    assert.equal(cleanText("第1️⃣章"), "第1章");
  });

  it("多个空白合成一个、去首尾空白；全角空格、换行与控制字符都算空白", () => {
    assert.equal(cleanText("  机械\t\n动力　 版  "), "机械 动力 版");
    assert.equal(cleanText("A&nbsp;&nbsp;B"), "A B");
    assert.equal(cleanText("A\u0001B\u007F"), "A B");
  });
});

describe("validateTsv", () => {
  const HEADER = ["# 注释", "# 列：kind\tmcmod_id\tcf\tmr\tzh\ten\tabbr"];
  const table = (...rows) => Buffer.from(`${[...HEADER, ...rows].join("\n")}\n`);
  const row = (...fields) => fields.join("\t");

  it("合格的表没有错误：扩展区汉字、128 字符的名字、u32 上限、全角斜杠都合格", () => {
    const errors = validateTsv(
      table(
        row("m", "1", "create", "create", "机械动力/Create 机械", "Create", "CR"),
        row("m", "2", "", "A.b_c-1", "\u{20000}", "", ""),
        row("m", "4294967295", `a${"b".repeat(127)}`, "", "机".repeat(128), "e".repeat(128), "a".repeat(128)),
        row("p", "1", "create", "create", "机械／动力", "", ""),
      ),
    );
    assert.deepEqual(errors, []);
  });

  const bad = [
    [row("m", "1", "a", "", "机械"), "应有 7 列，实际 5 列"],
    [row("x", "1", "a", "", "机械", "", ""), "kind 应为 m 或 p"],
    [row("m", "01", "a", "", "机械", "", ""), "mcmod_id 应为无前导零、u32 范围内的正整数"],
    [row("m", "0", "a", "", "机械", "", ""), "mcmod_id 应为"],
    [row("m", "4294967296", "a", "", "机械", "", ""), "mcmod_id 应为"],
    [row("m", "1", "Create", "", "机械", "", ""), "cf 不合格式"],
    [row("m", "1", "_a", "", "机械", "", ""), "cf 不合格式"],
    [row("m", "1", "a".repeat(129), "", "机械", "", ""), "cf 不合格式"],
    [row("m", "1", "", "a+b", "机械", "", ""), "mr 不合格式"],
    [row("m", "1", "", "-ab", "机械", "", ""), "mr 不合格式"],
    [row("m", "1", "", "a".repeat(65), "机械", "", ""), "mr 不合格式"],
    [row("m", "1", "", "", "机械", "", ""), "cf 与 mr 不能都空"],
    [row("m", "1", "a", "", "Create", "", ""), "zh 的主名不含汉字"],
    [row("m", "1", "a", "", "クリエイト", "", ""), "zh 的主名不含汉字"],
    [row("m", "1", "a", "", "Create/机械动力", "", ""), "zh 的主名不含汉字"],
    [row("m", "1", "a", "", "机械//动力", "", ""), "zh 的第 2 个名字是空的"],
    [row("m", "1", "a", "", "机械/", "", ""), "zh 的第 2 个名字是空的"],
    [row("m", "1", "a", "", "机".repeat(129), "", ""), "zh 的第 1 个名字超过 128 个字符"],
    [row("m", "1", "a", "", "机械", "e".repeat(129), ""), "en 超过 128 个字符"],
    [row("m", "1", "a", "", "机械", "", "a".repeat(129)), "abbr 超过 128 个字符"],
    [row("m", "1", "a", "", "机械", "Cre\u0007ate", ""), "en 含控制字符"],
    [`${row("m", "1", "a", "", "机械", "", "")}\r`, "含 CR，换行只能用 LF"],
    ["", "应有 7 列，实际 1 列"],
  ];
  for (const [line, reason] of bad) {
    it(`${JSON.stringify(line).slice(0, 60)}：${reason}`, () => {
      const errors = validateTsv(table(row("m", "1", "ok", "", "机械", "", ""), line));
      assert.equal(errors.length, 1, JSON.stringify(errors));
      assert.equal(errors[0].line, 4);
      assert.ok(errors[0].reason.includes(reason), errors[0].reason);
    });
  }

  it("不是 UTF-8 的行与开头的 BOM 都报出行号", () => {
    const broken = Buffer.concat([Buffer.from("# 注释\n"), Buffer.from([0x6d, 0x09, 0xff, 0x0a]), Buffer.from(row("m", "2", "a", "", "机械", "", ""))]);
    assert.deepEqual(validateTsv(broken), [{ line: 2, reason: "不是合法的 UTF-8" }]);
    assert.deepEqual(validateTsv(Buffer.from(`﻿${HEADER.join("\n")}\n`)), [{ line: 1, reason: "行首有 BOM" }]);
  });

  it("同一 kind 内条目号、cf、mr 各自不重复，跨 kind 可以相同；按 kind（m 在前）再按条目号升序", () => {
    const errors = validateTsv(
      table(
        row("m", "1", "a", "x", "机一", "", ""),
        row("m", "2", "a", "y", "机二", "", ""),
        row("m", "3", "b", "x", "机三", "", ""),
        row("m", "3", "c", "z", "机四", "", ""),
        row("p", "1", "a", "x", "机五", "", ""),
        row("m", "9", "d", "w", "机六", "", ""),
      ),
    );
    assert.deepEqual(errors, [
      { line: 4, reason: "cf a 与第 3 行重复" },
      { line: 5, reason: "mr x 与第 3 行重复" },
      { line: 6, reason: "mcmod_id 3 与第 5 行重复；没有按 kind（m 在前）再按条目号升序排列，上一条数据在第 5 行" },
      { line: 8, reason: "没有按 kind（m 在前）再按条目号升序排列，上一条数据在第 7 行" },
    ]);
  });

  it("check 命令：不合格时逐行报出行号并以 1 退出，合格时以 0 退出", () => {
    const badPath = tempPath("bad.tsv");
    writeFileSync(badPath, table(row("m", "1", "a", "", "机械", "", ""), row("m", "2", "", "", "动力", "", ""), row("m", "3", "c", "", "Create", "", "")));
    const failed = run("check", "--tsv", badPath);
    assert.equal(failed.status, 1, failed.stderr);
    assert.equal(failed.stderr, `${badPath} 第 4 行：cf 与 mr 不能都空\n${badPath} 第 5 行：zh 的主名不含汉字\n`);

    const goodPath = tempPath("good.tsv");
    writeFileSync(goodPath, table(row("m", "1", "a", "", "机械", "", "")));
    const passed = run("check", "--tsv", goodPath);
    assert.equal(passed.status, 0, passed.stderr);
    assert.equal(passed.stdout, `${goodPath} 合格\n`);
  });
});

describe("robots.txt", () => {
  it("点名本脚本的组优先于 * 组", () => {
    const rules = parseRobots("User-agent: *\nDisallow: /\n\nUser-agent: Other\nUser-agent: petalfallmodnames\nAllow: /class/\nDisallow: /class/add/\n");
    assert.equal(robotsAllows(rules, "/class/1.html"), true);
    assert.equal(robotsAllows(rules, "/class/add/1.html"), false);
    assert.equal(robotsAllows(rules, "/modpack/1.html"), true);
  });

  it("最长匹配说了算，一样长时 Allow 优先；* 与 $ 通配；注释与空 Disallow 不算规则", () => {
    const rules = parseRobots("User-agent: *  # 所有爬虫\nDisallow: /class/\nAllow: /class/*.html$\nDisallow:\nDisallow: /modpack/\nAllow: /modpack/\n");
    assert.equal(robotsAllows(rules, "/class/1.html"), true);
    assert.equal(robotsAllows(rules, "/class/1.html?x"), false);
    assert.equal(robotsAllows(rules, "/class/add/"), false);
    assert.equal(robotsAllows(rules, "/modpack/1.html"), true);
    assert.equal(robotsAllows(parseRobots("User-agent: other\nDisallow: /\n"), "/class/1.html"), true);
  });
});

describe("runCrawl", () => {
  const ROBOTS = "User-agent: *\nDisallow: /class/add/\nDisallow: /modpack/add/\n";
  const html = (id) => entryHtml({ zh: `模组${id}`, en: `Mod ${id}`, hrefs: [targetHref(`https://modrinth.com/mod/mod-${id}`)] });

  // 虚拟时钟：sleep 直接把时间往前拨，测得到请求间隔又不用真等
  function fakeSite(respond, { robots = ROBOTS, robotsStatus = 200 } = {}) {
    const site = { clock: 0, requests: [], logs: [], lowered: 0 };
    site.deps = {
      now: () => site.clock,
      sleep: async (ms) => {
        site.clock += ms;
      },
      log: (line) => site.logs.push(line),
      setPriority: () => {
        site.lowered += 1;
      },
      fetch: async (url, init) => {
        site.requests.push({ url, at: site.clock, init });
        if (url === `${SITE}/robots.txt`) return new Response(robots, { status: robotsStatus });
        return respond(url.slice(SITE.length), site.requests.length);
      },
    };
    return site;
  }
  const entryPages = () => fakeSite((path) => new Response(html(/\/(\d+)\.html$/.exec(path)[1]), { status: 200 }));
  const rawLine = (kind, id) => `${JSON.stringify({ kind, id, status: "ok", zh: "已有", en: "", abbr: "", links: [] })}\n`;
  const readRaw = (path) => parseRaw(readFileSync(path, "utf8"), path);
  const paths = (site) => site.requests.map((request) => request.url.slice(SITE.length));

  it("续跑：raw 里同种类已有的条目号跳过，不给 --from 时从同种类最大条目号的下一个开始", async () => {
    const out = tempPath("raw.jsonl");
    writeFileSync(out, rawLine("m", 1) + rawLine("m", 2) + rawLine("m", 4) + rawLine("p", 9));

    const first = entryPages();
    await runCrawl({ kind: "m", from: 1, to: 5, out }, first.deps);
    assert.deepEqual(paths(first), ["/robots.txt", "/class/3.html", "/class/5.html"]);

    const second = entryPages();
    await runCrawl({ kind: "m", to: 7, out }, second.deps);
    assert.deepEqual(paths(second), ["/robots.txt", "/class/6.html", "/class/7.html"]);

    const third = entryPages();
    await runCrawl({ kind: "p", to: 10, out }, third.deps);
    assert.deepEqual(paths(third), ["/robots.txt", "/modpack/10.html"]);

    const records = readRaw(out);
    assert.deepEqual(
      records.map((record) => `${record.kind}${record.id}`),
      ["m1", "m2", "m4", "p9", "m3", "m5", "m6", "m7", "p10"],
    );
    assert.deepEqual(records[4], { kind: "m", id: 3, status: "ok", zh: "模组3", en: "Mod 3", abbr: "", links: ["https://modrinth.com/mod/mod-3"], undecodable: [] });
  });

  it("每秒最多 1 个请求（robots.txt 也算），UA 固定、不跟随跳转，开始前降低优先级", async () => {
    const site = entryPages();
    await runCrawl({ kind: "m", from: 1, to: 4, out: tempPath("raw.jsonl") }, site.deps);
    assert.equal(site.requests.length, 5);
    for (const [index, request] of site.requests.entries()) {
      assert.equal(request.init.headers["User-Agent"], USER_AGENT);
      assert.equal(request.init.redirect, "manual");
      if (index > 0) assert.ok(request.at - site.requests[index - 1].at >= MIN_REQUEST_INTERVAL_MS, `第 ${index} 个请求离上一个太近`);
    }
    assert.match(USER_AGENT, /^PetalfallModNames\/\d+\.\d+\.\d+ \(\+https:\/\/petalfall\.org\)$/);
    assert.equal(site.lowered, 1);
  });

  it("404 记为 missing，跳转记为 redirect 并带上目标，MC 百科的提示页记为 empty，都写进 raw", async () => {
    const out = tempPath("raw.jsonl");
    const site = fakeSite((path) => {
      if (path === "/class/1.html") return new Response(html(1), { status: 200 });
      if (path === "/class/2.html") return new Response("not found", { status: 404 });
      if (path === "/class/3.html") return new Response(null, { status: 302, headers: { location: "/class/1.html" } });
      return new Response(NOTICE_PAGE, { status: 200 });
    });
    const stats = await runCrawl({ kind: "m", from: 1, to: 4, out }, site.deps);
    assert.deepEqual(stats, { written: 4, ok: 1, skipped: 3 });
    assert.deepEqual(readRaw(out).slice(1), [
      { kind: "m", id: 2, status: "missing", http: 404 },
      { kind: "m", id: 3, status: "redirect", http: 302, location: "/class/1.html" },
      { kind: "m", id: 4, status: "empty" },
    ]);
  });

  it("5xx、429、网络错误与认不出的页面退避重试，成功后照常写入", async () => {
    const out = tempPath("raw.jsonl");
    const failures = [() => new Response("", { status: 503 }), () => new Response("", { status: 429 }), () => Promise.reject(new TypeError("fetch failed")), () => new Response("<html>Just a moment</html>", { status: 200 })];
    let calls = 0;
    const site = fakeSite(() => (calls < failures.length ? failures[calls++]() : new Response(html(1), { status: 200 })));
    await runCrawl({ kind: "m", from: 1, to: 1, out }, site.deps);
    assert.equal(readRaw(out)[0].status, "ok");
    assert.equal(site.logs.filter((line) => line.includes("秒后重试")).length, 4);
    const gaps = site.requests.slice(2).map((request, index) => request.at - site.requests[index + 1].at);
    assert.deepEqual(gaps, [10_000, 30_000, 90_000, 270_000]);
  });

  it(`同一条目连续 ${MAX_ATTEMPTS} 次失败就停下抛错，之前写的行留在 raw 里`, async () => {
    const out = tempPath("raw.jsonl");
    const site = fakeSite((path) => (path === "/class/1.html" ? new Response(html(1), { status: 200 }) : new Response("", { status: 502 })));
    await assert.rejects(runCrawl({ kind: "m", from: 1, to: 3, out }, site.deps), { message: `${SITE}/class/2.html 连续 ${MAX_ATTEMPTS} 次失败，已停下：HTTP 502` });
    assert.deepEqual(readRaw(out).map((record) => record.id), [1]);
    assert.equal(paths(site).filter((path) => path === "/class/2.html").length, MAX_ATTEMPTS);
  });

  it("其余 4xx 不重试，直接停下", async () => {
    const site = fakeSite(() => new Response("", { status: 403 }));
    await assert.rejects(runCrawl({ kind: "m", from: 1, to: 1, out: tempPath("raw.jsonl") }, site.deps), { message: `${SITE}/class/1.html 返回 HTTP 403，已停下` });
    assert.equal(site.requests.length, 2);
  });

  it("robots.txt 不允许时不读任何条目；robots.txt 是 404 时按没有限制，5xx 时不开始", async () => {
    const out = tempPath("raw.jsonl");
    const denied = fakeSite(() => assert.fail("不该读条目"), { robots: "User-agent: *\nDisallow: /class/\n" });
    await assert.rejects(runCrawl({ kind: "m", from: 1, to: 2, out }, denied.deps), { message: "robots.txt 不允许读 /class/1.html，没有开始抓取" });
    assert.deepEqual(paths(denied), ["/robots.txt"]);

    const missing = fakeSite(() => new Response(html(1), { status: 200 }), { robotsStatus: 404 });
    await runCrawl({ kind: "m", from: 1, to: 1, out }, missing.deps);
    assert.equal(readRaw(out).length, 1);

    const broken = fakeSite(() => assert.fail("不该读条目"), { robotsStatus: 503 });
    await assert.rejects(runCrawl({ kind: "m", from: 2, to: 2, out }, broken.deps), { message: `${SITE}/robots.txt 返回 HTTP 503，没法确认能否抓取` });
  });

  it("raw 末尾的半行被截掉，那个条目重新抓", async () => {
    const out = tempPath("raw.jsonl");
    writeFileSync(out, `${rawLine("m", 1)}{"kind":"m","id":2,"sta`);
    const site = entryPages();
    await runCrawl({ kind: "m", to: 2, out }, site.deps);
    assert.deepEqual(paths(site), ["/robots.txt", "/class/2.html"]);
    assert.deepEqual(readRaw(out).map((record) => record.id), [1, 2]);
    assert.ok(site.logs[0].includes("末尾有不完整的一行"), site.logs[0]);
  });

  it(`不给 --to 时连续 ${END_AFTER_MISSES} 个条目不存在就停`, async () => {
    const out = tempPath("raw.jsonl");
    const site = fakeSite((path) => (path === "/class/1.html" ? new Response(html(1), { status: 200 }) : new Response("", { status: 404 })));
    const stats = await runCrawl({ kind: "m", out }, site.deps);
    assert.deepEqual(stats, { written: END_AFTER_MISSES + 1, ok: 1, skipped: END_AFTER_MISSES });
    assert.equal(paths(site).at(-1), `/class/${END_AFTER_MISSES + 1}.html`);
  });

  it("进度按固定间隔打一行，不是每个条目一行", async () => {
    const site = entryPages();
    await runCrawl({ kind: "m", from: 1, to: 300, out: tempPath("raw.jsonl") }, site.deps);
    // 300 个请求按每秒 1 个约 5 分钟：开始一行、每分钟一行、结束一行
    assert.equal(site.logs.length, 7, site.logs.join("\n"));
  });
});

describe("createLineBudget", () => {
  it("总行数封顶，到顶时打一行说明；过长的行截短", () => {
    const written = [];
    const log = createLineBudget((text) => written.push(text), 3);
    log("一");
    log("二".repeat(400));
    for (let i = 0; i < 10; i += 1) log("三");
    assert.equal(written.length, 3);
    assert.equal(written[0], "一\n");
    assert.equal(written[1], `${"二".repeat(300)}…\n`);
    assert.ok(written[2].includes("上限"), written[2]);
  });
});

describe("build", () => {
  const GENERATED_AT = "2026-12-02T00:00:00Z";
  const ok = (kind, id, zh, links, extra = {}) => ({ kind, id, status: "ok", zh, en: "", abbr: "", links, undecodable: [], ...extra });
  const dataRows = (text) => text.split("\n").filter((line) => line !== "" && !line.startsWith("#"));

  it("同一种类里同一个 slug 归条目号小的，后面的条目那一列留空并记进报告；两列都空的不收；跨种类不算重复", () => {
    const { text, report } = buildTable(
      [
        ok("m", 30, "后来的", ["https://www.curseforge.com/minecraft/mc-mods/create", "https://modrinth.com/mod/create-later"]),
        ok("m", 10, "机械动力", ["https://www.curseforge.com/minecraft/mc-mods/create", "https://modrinth.com/mod/create"]),
        ok("m", 20, "只有重复", ["https://modrinth.com/mod/create"]),
        ok("p", 5, "机械动力整合包", ["https://modrinth.com/project/create"]),
      ],
      { generatedAt: GENERATED_AT },
    );
    assert.deepEqual(dataRows(text), ["m\t10\tcreate\tcreate\t机械动力\t\t", "m\t30\t\tcreate-later\t后来的\t\t", "p\t5\t\tcreate\t机械动力整合包\t\t"]);
    assert.deepEqual(report.duplicates, [
      { kind: "m", id: 20, platform: "mr", slug: "create", keptId: 10 },
      { kind: "m", id: 30, platform: "cf", slug: "create", keptId: 10 },
    ]);
    assert.deepEqual(report.noLinks, [{ kind: "m", id: 20, zh: "只有重复" }]);
  });

  it("slug 不合格式或种类对不上的链接丢掉并记进报告，有合格的就用合格的，一个都没有的条目不收", () => {
    const { text, report } = buildTable(
      [
        ok("m", 5, "好坏都有", ["https://www.curseforge.com/minecraft/mc-mods/Bad_Upper", "https://www.curseforge.com/minecraft/mc-mods/good", "https://modrinth.com/mod/bad+slug"]),
        ok("m", 6, "只有坏的", ["https://modrinth.com/mod/bad+slug", "https://www.curseforge.com/minecraft/modpacks/pack"]),
        ok("m", 7, "只有别家", ["https://github.com/a/b"]),
      ],
      { generatedAt: GENERATED_AT },
    );
    assert.deepEqual(dataRows(text), ["m\t5\tgood\t\t好坏都有\t\t"]);
    assert.deepEqual(
      report.droppedLinks.map(({ id, platform, reason }) => [id, platform, reason]),
      [
        [5, "cf", "slug 不合格式"],
        [5, "mr", "slug 不合格式"],
        [6, "mr", "slug 不合格式"],
        [6, "cf", "分区 modpacks 与模组对不上"],
      ],
    );
    assert.deepEqual(report.noLinks.map((item) => item.id), [6, 7]);
  });

  it("清洗名字、缩写去方括号、名字里的 / 换成全角；主名不含汉字的不收；同一条目以后读到的为准；m 在前按条目号升序", () => {
    const cf = (slug) => [`https://www.curseforge.com/minecraft/mc-mods/${slug}`];
    const { text, counts, report } = buildTable(
      [
        ok("p", 2, "整合包（二）", ["https://modrinth.com/modpack/pack-two"]),
        ok("m", 9, "旧名字", cf("nine")),
        ok("m", 3, "​机械动力（Create）/ 别名 ", cf("create"), { en: "Create &amp; More", abbr: "[CR]" }),
        ok("m", 4, "Create Only", cf("create-only")),
        { kind: "m", id: 8, status: "missing", http: 404 },
        ok("m", 9, "新名字", cf("nine")),
      ],
      { generatedAt: GENERATED_AT },
    );
    assert.deepEqual(dataRows(text), [
      "m\t3\tcreate\t\t机械动力 (Create)／ 别名\tCreate & More\tCR",
      "m\t9\tnine\t\t新名字\t\t",
      "p\t2\t\tpack-two\t整合包 (二)\t\t",
    ]);
    assert.deepEqual(counts, { m: 2, p: 1 });
    assert.deepEqual(report.noHan, [{ kind: "m", id: 4, zh: "Create Only" }]);
    assert.deepEqual(text.split("\n").slice(0, 7), [
      "# 中文名对照表，由 .github/scripts/mod-names.mjs 生成，不要手改。",
      "# 来源：MC 百科（https://www.mcmod.cn），模组条目 https://www.mcmod.cn/class/<条目号>.html，整合包条目 https://www.mcmod.cn/modpack/<条目号>.html",
      "# 许可说明见数据目录的说明文件。",
      `# 生成时间：${GENERATED_AT}`,
      "# 条数：模组 2，整合包 1",
      "# 脚本版本：1.0.0",
      "# 列：kind\tmcmod_id\tcf\tmr\tzh\ten\tabbr",
    ]);
    assert.ok(text.endsWith("\n") && !text.includes("\r"));
    assert.deepEqual(validateTsv(Buffer.from(text)), []);
  });

  it("raw 里不合格的行报出文件与行号", () => {
    assert.throws(() => parseRaw(`${JSON.stringify({ kind: "m", id: 1, status: "empty" })}\n{oops\n`, "a.jsonl"), { message: "a.jsonl 第 2 行 不是合法的 JSON" });
    assert.throws(() => parseRaw(`${JSON.stringify({ kind: "x", id: 1, status: "empty" })}\n`, "a.jsonl"), { message: "a.jsonl 第 1 行：kind 应为 m 或 p" });
    assert.throws(() => parseRaw(`${JSON.stringify({ kind: "m", id: 1, status: "ok", zh: "机械", en: "", abbr: "" })}\n`, "a.jsonl"), { message: "a.jsonl 第 1 行：links 应为字符串数组" });
  });

  it("build 命令：读多个 raw，写出 TSV 与报告，写完的表重新校验合格后以 0 退出", () => {
    const rawM = tempPath("m.jsonl");
    const rawP = tempPath("p.jsonl");
    const lines = (...records) => records.map((record) => `${JSON.stringify(record)}\n`).join("");
    writeFileSync(rawM, lines(ok("m", 1, "机械动力", ["https://modrinth.com/mod/create"]), ok("m", 2, "重复", ["https://modrinth.com/mod/create"])));
    writeFileSync(rawP, lines(ok("p", 1, "整合包", ["https://www.curseforge.com/minecraft/modpacks/pack"], { undecodable: ["@@"] })));
    const out = tempPath("names.tsv");
    const reportPath = tempPath("report.txt");
    const result = run("build", "--raw", rawM, rawP, "--out", out, "--report", reportPath);
    assert.equal(result.status, 0, result.stderr);
    const text = readFileSync(out, "utf8");
    assert.match(text, /^# 生成时间：\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/m);
    assert.deepEqual(dataRows(text), ["m\t1\t\tcreate\t机械动力\t\t", "p\t1\tpack\t\t整合包\t\t"]);
    const report = readFileSync(reportPath, "utf8");
    assert.ok(report.includes("重复的 slug（保留条目号小的）：1\n"), report);
    assert.ok(report.includes("## 重复的 slug（保留条目号小的）\nm\t2\tmr\tcreate\t已归条目 1\n"), report);
    assert.ok(report.includes("## 解不开的外链\np\t1\t@@\n"), report);
    assert.equal(run("check", "--tsv", out).status, 0);
  });

  it("build 命令：raw 坏了以 1 退出并报出位置", () => {
    const raw = tempPath("bad.jsonl");
    writeFileSync(raw, "{oops\n");
    const result = run("build", "--raw", raw, "--out", tempPath("names.tsv"));
    assert.equal(result.status, 1);
    assert.ok(result.stderr.startsWith(`${raw} 第 1 行 不是合法的 JSON：`), result.stderr);
  });
});
