// 启动会话文案的繁体界面：挑句子的逻辑选到繁体，句末标点按繁体处理。
import { describe, expect, it } from "vitest";
import { failureCopy, failureToastLabel, LAUNCH_COPY, launchWarningCopy, phaseLabel, sentence, SESSION_COPY, type FailureContext } from "./session";

const STEVE: FailureContext = { accountName: "Steve", accountKind: "microsoft", javaPinned: false };

describe("启动会话的繁体文案", () => {
  it("阶段、副行与句末标点", () => {
    expect(phaseLabel("stopped", "cancelled")).toBe("已取消啟動");
    expect([0.4, 61.7].map(SESSION_COPY.played)).toEqual(["本次遊玩不到 1 分鐘", "本次遊玩 61 分鐘"]);
    expect([sentence("連線逾時"), sentence("連線逾時。")]).toEqual(["連線逾時。", "連線逾時。"]);
  });

  it("准入按种类各一句", () => {
    expect(LAUNCH_COPY.admission({ kind: "loading", by: "生存" })).toBe("「生存」正在啟動，完成後才能啟動其他實例");
    expect(LAUNCH_COPY.admission({ kind: "working_dir", by: "生存" })).toBe("「生存」正在執行，與此實例共用遊戲目錄。請為其中一個實例開啟版本隔離後再同時執行");
  });

  it("失败按码与参数挑句子，通知上用短写法", () => {
    const pinned = failureCopy("java_pinned_missing", { path: "C:/jdk/bin/java.exe", pinned_by: "global" }, STEVE);
    expect(pinned).toMatchObject({ title: "預設 Java 不存在", body: "找不到設定中固定的預設 Java：C:/jdk/bin/java.exe。", fix: { kind: "auto_default_java", label: "預設 Java 改回自動" } });
    expect(failureToastLabel(pinned.fix)).toBe("改回自動");
    expect(failureCopy("account_service_down", {}, { ...STEVE, accountKind: "authlib" }).body).toBe("登入服務發生故障，與帳號 Steve 無關。請稍後重試。");
  });

  it("下载与起进程失败：原因接在正文里、补上句号", () => {
    const params = { count: 2, reason: "無法讀寫 D:/mc/a.jar" };
    expect(failureCopy("files_failed", params, STEVE).body).toBe("已在所有下載來源上重試過。無法讀寫 D:/mc/a.jar。");
    expect(failureCopy("files_failed", { ...params, other_games: 1 }, STEVE).body).toBe("已在所有下載來源上重試過。無法讀寫 D:/mc/a.jar。檔案可能正被同時執行的遊戲佔用，請先結束其他遊戲再重試。");
    expect(failureCopy("spawn_failed", { message: "無法啟動 java.exe：存取被拒。 (os error 5)" }, STEVE)).toMatchObject({ body: "無法啟動 java.exe：存取被拒。 (os error 5)。", fix: { kind: "open_logs", label: "完整記錄檔" } });
  });

  it("启动提醒按码取标题与动作", () => {
    expect(launchWarningCopy("long_player_name")).toMatchObject({ title: "角色名稱超過 16 個字元", action: { kind: "manage_accounts", label: "管理帳號" } });
  });
});
