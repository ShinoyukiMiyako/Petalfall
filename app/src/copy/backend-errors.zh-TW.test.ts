// 繁体界面上后端错误的正文：参数写进句子，参数不全时退到笼统的一句，后端给的简体原因不露出来。
import { describe, expect, it } from "vitest";
import { backendErrorText, fileFailureText, launchCauseText } from "./backend-errors";
import { BACKEND_ERROR_TEXT } from "./backend-errors.zh-TW";

const text = (code: string, detail?: unknown) => backendErrorText({ code, message: "后端原文", detail });

describe("后端错误的繁体正文", () => {
  it.each(Object.keys(BACKEND_ERROR_TEXT))("%s：不带 detail 时没有漏填的参数，也不露出原文；句末不加句号", (code) => {
    const sentence = text(code);
    expect(sentence).toMatch(/\S[^。\s]$/);
    expect(sentence).not.toMatch(/undefined|null|\[object|后端原文/);
  });

  it("参数写进句子，点名最多三个", () => {
    expect(text("io", { path: "D:/mods/a.jar" })).toBe("無法讀寫 D:/mods/a.jar");
    expect(text("download_failed", { status: 503 })).toBe("下載失敗，伺服器傳回 HTTP 503");
    expect(text("java_failed", { network: "timeout" })).toBe("等候 Java 下載來源回應逾時");
    expect(text("instance_has_dependents", { id: "1.21", dependents: ["A", "B"] })).toBe("無法重新命名或刪除「1.21」，有其他實例依賴它：「A」、「B」");
    expect(text("instance_has_dependents", { id: "1.21", dependents: ["A", "B", "C", "D"] })).toBe("無法重新命名或刪除「1.21」，有其他實例依賴它：「A」、「B」、「C」等 4 個");
  });

  it("按原因码、种类分句", () => {
    expect(text("busy", { reason: "limit", phase: "running", version_id: "1.21" })).toBe("「1.21」正在執行，同一時間只能執行一個遊戲");
    expect(text("install_failed", { stage: "metadata" })).toBe("下載來源未傳回可用的內容");
    expect(text("instance_busy", { id: "1.21", activity: "modifying" })).toBe("實例「1.21」正在變更或匯出，請稍後重試");
    expect(text("instance_move_blocked", { id: "1.21", blocker: { kind: "insufficient_space", needed: 3 * 1024 ** 3, available: 1024 ** 3 } })).toBe("目標磁碟空間不足：需要 3.0 GB，可用 1.0 GB");
  });

  it("实例写不成整合包：同一句既单独显示，也接在「无法发布」后面", () => {
    expect(text("modpack_export_unsupported", { id: "a", reason: "version_unknown" })).toBe("無法辨識此實例的遊戲版本，不能寫入整合包");
  });

  it("启动失败的原因按种类写繁体，不带后端的中文原文", () => {
    const message = "后端原文";
    expect(launchCauseText({ kind: "size_mismatch", message, url: "https://a/a.jar", expected: 2048, actual: 100 })).toBe("https://a/a.jar 的檔案大小不符（應為 2048 位元組，實際為 100 位元組）");
    expect(launchCauseText({ kind: "java_unusable", message, major: 21 })).toBe("剛下載的 Java 21 無法執行");
    expect(launchCauseText({ kind: "other", message })).toBe("原因請見完整記錄檔");
  });

  it("码表里没有的码带上码；文件读写失败按系统错误码取句", () => {
    expect(text("retired_code")).toBe("發生錯誤（retired_code）");
    expect(fileFailureText(["拒绝访问。 (os error 5)"])).toBe("沒有存取檔案的權限");
    expect(fileFailureText(["a.jar 不是 mods 目录里的 Mod 文件名"])).toBe("無法讀取或變更檔案");
  });
});
