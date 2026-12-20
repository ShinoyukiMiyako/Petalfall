import { describe, expect, it } from "vitest";
import { THIRD_PARTY_COPY } from "../copy/third-party";
import { APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW } from "../lib/app-info";
import { filterThirdParty, THIRD_PARTY_LIMITS, thirdPartyPlain } from "./third-party-text";

const plainText = (text: string) => ({ kind: "text", text, authored: false, commandHint: false, truncated: false });
const mask = (n: number) => THIRD_PARTY_COPY.mask.repeat(n);

describe("第三方文字过滤", () => {
  it("常见的整合包名、版本号与简称原样通过", () => {
    for (const name of ["BetterMC", "Fabulously Optimized 6.4.1", "RLCraft 2.9.3", "ATM10", "1.21.1-NEOFORGE", "BETTERMC"]) {
      expect(filterThirdParty(name, "project_name")).toEqual(plainText(name));
    }
  });

  it("规整：全角转半角，去掉控制字符、零宽字符与双向控制符，连续空白合成一个", () => {
    expect(filterThirdParty("ＡＴＭ１０", "project_name")).toEqual(plainText("ATM10"));
    expect(filterThirdParty("  Better\t\n MC\u0007 ", "project_name")).toEqual(plainText("Better MC"));
    expect(filterThirdParty("Sodi​um﻿", "mod_title")).toEqual(plainText("Sodium"));
    expect(filterThirdParty("‮exe.txt⁦", "file_name")).toEqual(plainText("exe.txt"));
  });

  it("微软登录地址整段隐藏，不分大小写，全角与零宽字符拆开的写法同样认得", () => {
    for (const raw of [
      "打开 https://www.microsoft.com/link 领取奖励",
      "MICROSOFT.COM/DEVICELOGIN",
      "访问 aka.ms/remoteconnect",
      "login.live.com",
      "https://login.microsoftonline.com/common",
      "ａｋａ．ｍｓ／ｒｅｍｏｔｅｃｏｎｎｅｃｔ",
      "aka​.ms/x",
      "micro‍soft.com/link",
      "aka。ms/x",
    ]) {
      expect(filterThirdParty(raw, "version_name")).toEqual({ kind: "hidden" });
    }
  });

  it("登录代码形状的记号只在同一段里有登录相关的词时才隐藏", () => {
    expect(filterThirdParty("登录代码 ABCD1234", "version_name")).toEqual({ kind: "hidden" });
    expect(filterThirdParty("Enter code FQK5HW3UF", "version_name")).toEqual({ kind: "hidden" });
    expect(filterThirdParty("领取披风：WXYZ-9876", "version_name")).toEqual({ kind: "hidden" });
    expect(filterThirdParty("Link your account: QWERTYUI", "version_name")).toEqual({ kind: "hidden" });
    for (const word of ["微軟", "登入", "登錄", "代碼", "驗證", "輸入", "披風"]) {
      expect(filterThirdParty(`${word} ABCD1234`, "version_name"), word).toEqual({ kind: "hidden" });
    }
    // 没有上下文
    expect(filterThirdParty("ABCD1234", "version")).toEqual(plainText("ABCD1234"));
    expect(filterThirdParty("WXYZ-9876", "version")).toEqual(plainText("WXYZ-9876"));
    // 有上下文但不是代码形状：纯数字、小写、长度不对、贴着别的字母数字
    expect(filterThirdParty("code 12345678", "version_name")).toEqual(plainText("code 12345678"));
    expect(filterThirdParty("code abcd1234", "version_name")).toEqual(plainText("code abcd1234"));
    expect(filterThirdParty("code ABC1234", "version_name")).toEqual(plainText("code ABC1234"));
    expect(filterThirdParty("code xABCD12345", "version_name")).toEqual(plainText("code xABCD12345"));
  });

  it("冒充性字样逐字隐去并标作者写的名称，不分大小写；「官方」「系统」不改", () => {
    expect(filterThirdParty(`${APP_NAME}官方整合包`, "project_name")).toEqual({
      kind: "text",
      text: `${mask(Array.from(APP_NAME).length)}官方整合包`,
      authored: true,
      commandHint: false,
      truncated: false,
    });
    expect(filterThirdParty(`${APP_NAME_EN.toUpperCase()} Pack`, "project_name")).toMatchObject({ text: `${mask(APP_NAME_EN.length)} Pack`, authored: true });
    expect(filterThirdParty("microsoft 安全中心 客服", "member")).toMatchObject({ text: `${mask(9)} ${mask(4)} ${mask(2)}`, authored: true });
    expect(filterThirdParty("微软 Mojang 联名", "project_name")).toMatchObject({ text: `${mask(2)} ${mask(6)} 联名`, authored: true });
    expect(filterThirdParty(`${APP_NAME_ZH_TW}與微軟聯名`, "project_name")).toMatchObject({ text: `${mask(2)}與${mask(2)}聯名`, authored: true });
    expect(filterThirdParty("Ｍｏｊａｎｇ", "project_name")).toMatchObject({ text: mask(6), authored: true });
    expect(filterThirdParty("官方系统优化", "project_name")).toEqual(plainText("官方系统优化"));
  });

  it("提到系统命令只加标记，文字不改", () => {
    for (const raw of ["运行 PowerShell -c x", "pwsh", "mshta http://x", "cmd.exe /c", "wscript a.vbs", "cscript", "rundll32", "regsvr32", "certutil -urlcache", "按 Win + R 输入"]) {
      const shown = filterThirdParty(raw, "version_name");
      expect(shown).toEqual({ kind: "text", text: raw, authored: false, commandHint: true, truncated: false });
    }
    expect(filterThirdParty("cmd", "version_name")).toEqual(plainText("cmd"));
  });

  it("后端已遮的全角「＊」原样保留，不随规整折成半角", () => {
    expect(filterThirdParty(`${mask(2)}ＡＴＭ１０`, "project_name")).toMatchObject({ kind: "text", text: `${mask(2)}ATM10` });
  });

  it("后端已遮的名称同样标作者写的名称；作者自己写的单个全角星号不算遮过", () => {
    expect(filterThirdParty(`${mask(2)}官方生存服`, "project_name")).toEqual({ ...plainText(`${mask(2)}官方生存服`), authored: true });
    expect(thirdPartyPlain(`${mask(9)} ${mask(2)}主服`, "project_name")).toBe(`${mask(9)} ${mask(2)}主服（${THIRD_PARTY_COPY.authored}）`);
    expect(filterThirdParty("＊生存服＊", "project_name")).toEqual(plainText("＊生存服＊"));
  });

  it("按码点截到上限，超出时末尾换成省略号；四字节的字只算一个", () => {
    // 扩展区汉字占两个 UTF-16 码元，NFKC 不改它
    const wide = "\u{20000}";
    const limit = THIRD_PARTY_LIMITS.project_name;
    const exact = wide.repeat(limit);
    expect(filterThirdParty(exact, "project_name")).toEqual(plainText(exact));
    const shown = filterThirdParty(wide.repeat(limit + 5), "project_name");
    if (shown.kind !== "text") throw new Error("不该隐藏");
    expect(Array.from(shown.text)).toHaveLength(limit);
    expect(shown.text.endsWith(`${wide}…`)).toBe(true);
    expect(shown.truncated).toBe(true);
    expect(filterThirdParty("a".repeat(THIRD_PARTY_LIMITS.path + 1), "path")).toMatchObject({ kind: "text", truncated: true });
  });

  it("更新说明保留换行：行内空白合并，行首行尾的空白去掉，连续空行只留一行，判定照样按整段做", () => {
    expect(filterThirdParty("  新增 helper\t 组件 \r\n\r\n\r\n\r\n- 修复进服崩溃\n", "notes")).toEqual(plainText("新增 helper 组件\n\n- 修复进服崩溃"));
    // 任何一行出现登录地址或登录代码，整段隐藏
    expect(filterThirdParty("更新后请访问\naka.ms/remoteconnect 领取", "notes")).toEqual({ kind: "hidden" });
    expect(filterThirdParty("第一行\n输入代码 ABCD1234", "notes")).toEqual({ kind: "hidden" });
    expect(filterThirdParty("与微软合作\n第二行", "notes")).toMatchObject({ text: `与${mask(2)}合作\n第二行`, authored: true });
    expect(filterThirdParty("第一行\n按 Win+R 运行", "notes")).toMatchObject({ text: "第一行\n按 Win+R 运行", commandHint: true });
    // 常用的中文全角标点不折成半角；句点、斜杠与字母照常折，拆开登录地址的写法照样认得
    expect(filterThirdParty("冬季更新，内容如下：（共三项）！？；", "notes")).toEqual(plainText("冬季更新，内容如下：（共三项）！？；"));
    expect(filterThirdParty("说明\n访问 ａｋａ．ｍｓ／ｘ", "notes")).toEqual({ kind: "hidden" });
    // 其余字段仍把换行合成空格
    expect(filterThirdParty("第一行\n第二行", "description")).toEqual(plainText("第一行 第二行"));
  });

  it("名称、简介、版本名与成员名同样保留常用的中文全角标点，文件名、路径与版本号照旧折成半角", () => {
    const prose = "轻量，联机：（生存）！？；";
    for (const field of ["project_name", "version_name", "mod_title", "member", "description"] as const) {
      expect(filterThirdParty(prose, field), field).toEqual(plainText(prose));
    }
    for (const field of ["version", "file_name", "path"] as const) {
      expect(filterThirdParty("整合包（正式版），附件：说明", field), field).toEqual(plainText("整合包(正式版),附件:说明"));
    }
    // 留着标点不影响判定：全角字母与句点照常折，登录地址照样认得
    expect(filterThirdParty("领取：ａｋａ．ｍｓ／ｘ", "description")).toEqual({ kind: "hidden" });
  });
});

describe("纯文字的写法", () => {
  it("隐藏的换成统一说法，冒充的后接作者写的名称，其余原样", () => {
    expect(thirdPartyPlain("aka.ms/x", "version")).toBe(THIRD_PARTY_COPY.hidden);
    expect(thirdPartyPlain("Mojang Pack", "project_name")).toBe(`${mask(6)} Pack（${THIRD_PARTY_COPY.authored}）`);
    expect(thirdPartyPlain("Fabulously Optimized", "project_name")).toBe("Fabulously Optimized");
  });
});
