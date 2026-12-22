// 繁体界面上后端错误的正文：参数写进句子，参数不全时退到笼统的一句，后端给的简体原因不露出来。
import { describe, expect, it } from "vitest";
import { APP_NAME_ZH_TW } from "../lib/app-info";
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
    expect(text("pack_folder_is_pool", { instances: ["A", "B"], kind: "shader" })).toBe("「A」、「B」的光影資料夾就是共用池，請改為從共用池移除");
  });

  it("按原因码、种类分句", () => {
    expect(text("busy", { reason: "limit", phase: "running", version_id: "1.21" })).toBe("「1.21」正在執行，同一時間只能執行一個遊戲");
    expect(text("instance_name_invalid", { name: "한글", rule: "unreadable", char: "한" })).toBe("此電腦上的 Java 無法讀取「한」，請更換此字元");
    expect(text("install_failed", { stage: "metadata" })).toBe("下載來源未傳回可用的內容");
    expect(text("instance_busy", { id: "1.21", activity: "modifying" })).toBe("實例「1.21」正在變更或匯出，請稍後重試");
    expect(text("instance_move_blocked", { id: "1.21", blocker: { kind: "insufficient_space", needed: 3 * 1024 ** 3, available: 1024 ** 3 } })).toBe("目標磁碟空間不足：需要 3.0 GB，可用 1.0 GB");
  });

  it("备份或导出存档时有打不进包的项：说是哪一项、为什么，不说备份坏了", () => {
    expect(text("world_entry_unpackable", { path: "D:/saves/w", entry: "link", rule: "symlink" })).toBe("D:/saves/w 中的「link」是符號連結，無法打包");
    expect(text("world_entry_unpackable", { path: "D:/saves/w", entry: "data/x\u{FFFD}y", rule: "not_unicode" })).toBe("D:/saves/w 中的「data/x\u{FFFD}y」名稱不是有效的 Unicode，無法打包");
    expect(text("world_entry_unpackable", {})).toBe("存檔中有無法打包的項目");
  });

  it("CurseForge 拒绝下载密钥：带不带状态码都与任务失败原因同一说法，不让玩家去设环境变量", () => {
    const sentence = `無法連線到 CurseForge，更新${APP_NAME_ZH_TW}後可能恢復`;
    expect(text("curseforge_key_rejected", { realm: "curseforge", url: "https://edge.forgecdn.net/files/1/2/a.jar", status: 401 })).toBe(sentence);
    expect(text("curseforge_key_rejected")).toBe(sentence);
  });

  it("OptiFine 装不上时按原因写出是哪一种", () => {
    expect(text("install_failed", { reason: "optifine_build_not_found", mc_version: "1.20.1", edition: "HD_U_I6" })).toBe("找不到適用於 Minecraft 1.20.1 的 OptiFine HD_U_I6");
    expect(text("install_failed", { reason: "optifine_loader_unsupported", loader: "Fabric" })).toBe("OptiFine 無法與 Fabric 一起安裝，只能單獨安裝或與 Forge、NeoForge 一起安裝");
    expect(text("install_failed", { reason: "optifine_loader_incompatible", edition: "HD_U_K3", loader: "NeoForge", loader_version: "26.3.0.118" })).toBe("OptiFine HD_U_K3 不支援 NeoForge 26.3.0.118");
    expect(text("install_failed", { reason: "optifine_jar_mismatch", expected: "OptiFine_1.20.1_HD_U_I6", found: null })).toBe("OptiFine 檔案與所選版本不符：應為 OptiFine_1.20.1_HD_U_I6，無法讀取檔案中的版本");
    expect(text("install_failed", { reason: "optifine_patch_failed", exit_code: 1 })).toBe("OptiFine 修補程式執行失敗（結束代碼 1）");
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

  it.each([
    [{ field: "ui_scale", reason: "scale_too_large", percent: 150 }, "目前螢幕的可用區域不足，無法以 150% 顯示介面。請選擇較小的縮放比例"],
    [{ field: "url", reason: "bad_auth_server", url: "ftp://x" }, "「ftp://x」不是有效的網址"],
    [{ field: "proxyHost", reason: "bad_proxy_host", host: "127.0.0.1:7890" }, "代理伺服器主機「127.0.0.1:7890」無效。請只填寫主機名稱或 IP，連接埠另外填寫"],
    [{ field: "proxyPort", reason: "bad_proxy_port", port: 0 }, "代理伺服器連接埠須在 1 到 65535 之間，不能是 0"],
    [{ reason: "proxy_incomplete" }, "請同時填寫代理伺服器的主機與連接埠"],
    [{ reason: "bad_proxy_address", url: "http://a%b:80" }, "代理伺服器位址「http://a%b:80」無效，請檢查主機與連接埠"],
    [{ field: "defaultJava", reason: "java_missing", path: "D:/jdk/bin/java.exe" }, "D:/jdk/bin/java.exe 已不存在，請選擇其他 Java"],
    [{ field: "world", reason: "world_missing", world: "w1" }, "存檔「w1」不存在"],
    [{ field: "started_at", reason: "launch_log_missing" }, "該次啟動的記錄檔已不再保留"],
    [{ field: "path", reason: "not_launcher_output" }, `只能定位由${APP_NAME_ZH_TW}產生的檔案。檔案可能已移動或刪除`],
    [{ field: "dest", reason: "dest_parent_missing" }, "匯出位置所在的資料夾不存在"],
    [{ field: "dest", reason: "dest_inside_world" }, "不能匯出到此存檔自身的資料夾中，請選擇其他位置"],
    [{ field: "accountUuid", reason: "expired", uuid: "u" }, "帳號登入已失效，請重新登入後再更換皮膚或披風"],
    [{ reason: "plugin_preview_expired" }, "安裝預覽已過期，請重新選擇外掛"],
    [{ reason: "plugin_changed", id: "clock-plus" }, "外掛 clock-plus 剛剛有變更，請重試"],
    [{ field: "pack_name", rule: "too_long", max: 64 }, "整合包名稱最多 64 個字元"],
    [{ field: "version", rule: "empty" }, "請填寫版本號碼"],
    [{ field: "summary", rule: "too_long", max: 256 }, "簡介最多 256 個字元"],
    [{ field: "destination", rule: "relative" }, "輸出位置必須是從磁碟機代號開始的完整路徑"],
  ])("填的、选的用不了时说清是哪一种：%o", (detail, sentence) => {
    expect(text("invalid_argument", detail)).toBe(sentence);
  });

  it.each([
    [{ reason: "not_jar", file_name: "sodium.zip" }, "sodium.zip 不是 .jar 檔案"],
    [{ reason: "unusable_name", file_name: "a:b.jar" }, "「a:b.jar」不是可放入 mods 資料夾的檔案名稱"],
    [{ reason: "not_file", file_name: "folder.jar" }, "folder.jar 不是檔案"],
    [{ reason: "empty", file_name: "sodium.jar" }, "sodium.jar 是空的檔案"],
    [{ reason: "name_taken", file_name: "sodium.jar" }, "mods 資料夾中已有 sodium.jar。請先移除該檔案再新增"],
    [{ reason: "mod_installed", existing: "sodium-0.6.jar" }, "實例中已有相同的模組（sodium-0.6.jar）。請先移除該模組再新增"],
  ])("本地 jar 加不进实例时说清是哪一种：%o", (detail, sentence) => {
    expect(text("local_mod_refused", { path: "D:/下载/a.jar", ...detail })).toBe(sentence);
  });

  it.each([
    [{ reason: "text_length", field: "pack_name", max: 64 }, "整合包名稱的長度須在 1 到 64 個字元之間"],
    [{ reason: "control_char", field: "server_name", text: "主服\t一區" }, "伺服器名稱「主服\t一區」含有定位字元或其他控制字元，請刪除後重試"],
    [{ reason: "valid_days", max: 3650 }, "有效天數須在 1 到 3650 之間"],
    [{ reason: "server_address", address: "mc.example.org:99999" }, "「mc.example.org:99999」不是有效的伺服器位址，請檢查主機與連接埠"],
    [{ reason: "file_too_large", path: "resourcepacks/big.zip", size: 5 * 1024 ** 3, max: 4 * 1024 ** 3 }, "檔案 resourcepacks/big.zip 過大，無法發布：大小為 5.0 GB，上限為 4.0 GB"],
    [{ reason: "file_changed", path: "D:/mc/config/a.toml" }, "發布期間檔案 D:/mc/config/a.toml 的內容有變更，已停止發布。請確認沒有其他程式正在使用此檔案，然後重試"],
    [{ reason: "缺少 format" }, "整合包清單無效，無法套用"],
  ])("发布时清单不合规，服主能改的说清是哪一项：%o", (detail, sentence) => {
    expect(text("signed_manifest_invalid", detail)).toBe(sentence);
  });

  it("码表里没有的码带上码；文件读写失败按系统错误码取句", () => {
    expect(text("retired_code")).toBe("發生錯誤（retired_code）");
    expect(fileFailureText(["拒绝访问。 (os error 5)"])).toBe("沒有存取檔案的權限");
    expect(fileFailureText(["a.jar 不是 mods 目录里的 Mod 文件名"])).toBe("無法讀取或變更檔案");
  });
});
