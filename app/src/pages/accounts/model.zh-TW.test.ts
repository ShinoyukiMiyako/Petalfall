// 繁体界面的账户页推导：删除确认的几句后果直接相接，用词按台湾的说法。
import { expect, it } from "vitest";
import type { Account } from "../../domain/adapt";
import { deleteConfirm, kindLine } from "./model";

const sakura: Account = {
  uuid: "uuid-Sakura",
  name: "Sakura",
  kind: "authlib",
  authServer: "LittleSkin",
  serverUrl: "https://littleskin.cn/api/yggdrasil/",
  username: null,
  addedAt: 1_700_000_000_000,
  status: "ok",
  lastVerifiedAt: 1_700_000_100_000,
};

it("删除最后一个账户、游戏正用着它", () => {
  expect(deleteConfirm(sakura, [sakura], sakura.uuid, true)).toEqual({
    title: "刪除帳號 Sakura？",
    body: "將僅移除登入資訊，不影響任何存檔。這是最後一個帳號，刪除後需要再新增帳號才能啟動遊戲。正在執行的遊戲不受影響。",
    confirmLabel: "刪除帳號",
  });
});

it("类型行：外置登录带上服务器名，离线账户写明能用在哪里", () => {
  expect(kindLine(sakura).text).toBe("外置登入 · LittleSkin");
  expect(kindLine({ ...sakura, kind: "offline", authServer: null, serverUrl: null }).text).toBe("離線帳號 · 不經過驗證，僅用於單人遊戲與離線伺服器");
});
