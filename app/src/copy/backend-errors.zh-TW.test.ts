// 繁体界面上后端错误的正文：参数写进句子，参数不全时退到笼统的一句，后端给的简体原因不露出来。
import { describe, expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import { backendErrorText, fileFailureText } from "./backend-errors";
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
    expect(text("instance_busy", { id: "1.21", activity: "modifying" })).toBe("實例「1.21」正在變更或匯出，請稍後重試");
    expect(text("instance_move_blocked", { id: "1.21", blocker: { kind: "insufficient_space", needed: 3 * 1024 ** 3, available: 1024 ** 3 } })).toBe("目標磁碟空間不足：需要 3.0 GB，可用 1.0 GB");
  });

  it.each([
    [{ field: "ui_scale", reason: "scale_too_large", percent: 150 }, "目前螢幕的可用區域不足，無法以 150% 顯示介面。請選擇較小的縮放比例"],
    [{ field: "url", reason: "bad_auth_server", url: "ftp://x" }, "「ftp://x」不是有效的網址"],
    [{ field: "proxyHost", reason: "bad_proxy_host", host: "127.0.0.1:7890" }, "代理伺服器主機「127.0.0.1:7890」無效。請只填寫主機名稱或 IP，連接埠另外填寫"],
    [{ field: "proxyPort", reason: "bad_proxy_port", port: 0 }, "代理伺服器連接埠須在 1 到 65535 之間，不能是 0"],
    [{ reason: "proxy_incomplete" }, "請同時填寫代理伺服器的主機與連接埠"],
    [{ reason: "bad_proxy_address", url: "http://a%b:80" }, "代理伺服器位址「http://a%b:80」無效，請檢查主機與連接埠"],
    [{ field: "defaultJava", reason: "java_missing", path: "D:/jdk/bin/java.exe" }, "D:/jdk/bin/java.exe 已不存在，請選擇其他 Java"],
    [{ field: "world", reason: "world_missing", world: "w1" }, "存檔「w1」不存在"],
    [{ field: "path", reason: "not_launcher_output" }, `只能定位由${APP_NAME_ZH_TW}產生的檔案。檔案可能已移動或刪除`],
    [{ field: "dest", reason: "dest_parent_missing" }, "匯出位置所在的資料夾不存在"],
    [{ field: "dest", reason: "dest_inside_world" }, "不能匯出到此存檔自身的資料夾中，請選擇其他位置"],
    [{ field: "accountUuid", reason: "expired", uuid: "u" }, "帳號登入已失效，請重新登入後再更換皮膚或披風"],
    [{ reason: "plugin_preview_expired" }, "安裝預覽已過期，請重新選擇外掛"],
    [{ reason: "plugin_changed", id: "clock-plus" }, "外掛 clock-plus 剛剛有變更，請重試"],
  ])("填的、选的用不了时说清是哪一种：%o", (detail, sentence) => {
    expect(text("invalid_argument", detail)).toBe(sentence);
  });

  it("码表里没有的码带上码；文件读写失败按系统错误码取句", () => {
    expect(text("retired_code")).toBe("發生錯誤（retired_code）");
    expect(fileFailureText(["拒绝访问。 (os error 5)"])).toBe("沒有存取檔案的權限");
    expect(fileFailureText(["a.jar 不是 mods 目录里的 Mod 文件名"])).toBe("無法讀取或變更檔案");
  });
});
