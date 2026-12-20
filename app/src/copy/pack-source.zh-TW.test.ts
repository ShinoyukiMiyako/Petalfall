import { expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { fileUnavailableText, unreachableText } from "./pack-source";

it("unreachableText 按原因给繁体句子，密钥缺失与被拒是同一句", () => {
  expect(unreachableText("curseforge", "key_missing")).toBe(`無法連線到 CurseForge，更新${APP_NAME_ZH_TW}後可能恢復`);
  expect(unreachableText("curseforge", "key_rejected")).toBe(unreachableText("curseforge", "key_missing"));
  expect(unreachableText("modrinth", "rate_limited")).toBe("Modrinth 請求過於頻繁，請稍後重試");
  expect(unreachableText("modrinth", "server_error")).toBe("Modrinth 服務暫時無法使用，請稍後重試");
  expect(unreachableText("modrinth", "incomplete")).toBe("無法完整讀取 Modrinth 的版本資訊，請稍後重試");
  expect(unreachableText("modrinth", "network")).toBe("無法連線到 Modrinth");
});

it("fileUnavailableText 按状态给繁体句子，认不出的状态用通用的一句", () => {
  expect(fileUnavailableText("malware")).toBe("此版本引用了平台上被標記為惡意程式碼的檔案，無法更新");
  expect(fileUnavailableText("withdrawn")).toBe("此版本引用了平台上已下架或封存的檔案，無法更新");
  expect(fileUnavailableText("missing")).toBe("此版本引用了平台上已不存在的檔案，無法更新");
  expect(fileUnavailableText("future_state")).toBe("此版本引用了平台上已無法使用的檔案，無法更新");
});
