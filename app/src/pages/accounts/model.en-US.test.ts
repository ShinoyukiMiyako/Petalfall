// 英文界面的账户页推导：删除确认的几句后果之间要有空格，类型行按账户类型取句子。
import { describe, expect, it } from "vitest";
import type { Account } from "../../domain/adapt";
import { ACCOUNTS_COPY, SKIN_COPY } from "./copy";
import { deleteConfirm, kindLine } from "./model";

function account(name: string, kind: Account["kind"]): Account {
  return {
    uuid: `uuid-${name}`,
    name,
    kind,
    authServer: kind === "authlib" ? "LittleSkin" : null,
    serverUrl: kind === "authlib" ? "https://littleskin.cn/api/yggdrasil/" : null,
    username: null,
    addedAt: 1_700_000_000_000,
    status: "ok",
    lastVerifiedAt: kind === "offline" ? null : 1_700_000_100_000,
  };
}

const microsoft = account("Hanami", "microsoft");
const authlib = account("Sakura", "authlib");
const offline = account("Steve", "offline");

describe("删除确认", () => {
  it("几句后果以空格相接，切到谁、要不要重新登录、正在运行的游戏各说一句", () => {
    expect(deleteConfirm(microsoft, [microsoft, offline], microsoft.uuid, true)).toEqual({
      title: "Delete account Hanami?",
      body: "Only the sign-in info will be removed. Your worlds won't be affected. The current account will switch to Steve. To use this account later, you'll need to sign in again. Running games won't be affected.",
      confirmLabel: "Delete account",
    });
  });

  it("不知道会切回哪一个时只说是哪一类", () => {
    expect(deleteConfirm(offline, [microsoft, authlib, offline], offline.uuid, false).body).toBe(
      "Only the sign-in info will be removed. Your worlds won't be affected. The current account will switch back to the Microsoft or authlib-injector account you used before.",
    );
  });
});

it("类型行按账户类型取句子，外置登录带上服务器名", () => {
  expect([microsoft, authlib, offline].map((a) => kindLine(a).text)).toEqual([
    "Microsoft account · Game ownership verified",
    "authlib-injector · LittleSkin",
    "Offline account · Not verified, for singleplayer and offline-mode servers only",
  ]);
});

it("数量按单复数写", () => {
  expect([1, 2].map((n) => ACCOUNTS_COPY.subtitle(n, "Steve"))).toEqual(["1 account · The game launches as “Steve”", "2 accounts · The game launches as “Steve”"]);
  expect([1, 30].map(SKIN_COPY.cooldown)).toEqual(["Too many requests. Try again in 1 second", "Too many requests. Try again in 30 seconds"]);
});
