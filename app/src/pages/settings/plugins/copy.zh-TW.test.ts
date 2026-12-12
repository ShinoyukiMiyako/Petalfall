// 插件分区的繁体表：./model 按种类挑出的句子。
import { expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../../../lib/app-info";
import { permissionTitle, statusNote, statusTag } from "./model";

it("繁体的权限与状态按种类写", () => {
  expect(permissionTitle({ kind: "network", host: "*.example.net" })).toBe("可連線到 *.example.net");
  expect(permissionTitle({ kind: "open_url", host: "example.net" })).toBe("點選後可用瀏覽器開啟 example.net 的網頁");
  expect(statusTag("needs_newer_launcher")).toEqual({ label: `需要較新版本的${APP_NAME_ZH_TW}`, tone: "warn" });
  expect(statusNote("needs_newer_launcher")).toEqual({ text: `此外掛需要較新版本的${APP_NAME_ZH_TW}，已停用。請更新${APP_NAME_ZH_TW}。`, tone: "warn" });
});
