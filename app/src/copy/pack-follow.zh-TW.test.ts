import { expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { PACK_GATE_COPY } from "./pack-follow";

it("放行通知按连不上的原因给繁体句子，都写明按哪个版本启动", () => {
  const body = PACK_GATE_COPY.notice.unreachableBody;
  expect(body("curseforge", "key_missing", "1.4.0")).toBe(`未能連線到 CurseForge，更新${APP_NAME_ZH_TW}後可能恢復。已使用目前版本 1.4.0 啟動`);
  expect(body("curseforge", "key_rejected", "1.4.0")).toBe(body("curseforge", "key_missing", "1.4.0"));
  expect(body("modrinth", "rate_limited", "1.4.0")).toBe("Modrinth 請求過於頻繁，已使用目前版本 1.4.0 啟動");
  expect(body("modrinth", "server_error", "1.4.0")).toBe("Modrinth 服務暫時無法使用，已使用目前版本 1.4.0 啟動");
  expect(body("modrinth", "incomplete", "1.4.0")).toBe("未能完整讀取 Modrinth 的版本資訊，已使用目前版本 1.4.0 啟動");
  expect(body("modrinth", "network", "1.4.0")).toBe("網路連線逾時或中斷，已使用目前版本 1.4.0 啟動");
});
