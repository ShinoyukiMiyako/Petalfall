import { describe, expect, it } from "vitest";
import { CRASH_SOURCE_LABEL } from "../../copy/crash";
import { lastLaunchLabel, matchedLineLabel, suspectToggleLabel, trialScopeLabel } from "./logs-copy";

describe("日志与崩溃诊断的繁体挑句", () => {
  it("最近一次启动以崩溃结束时多写一段", () => {
    expect(lastLaunchLabel("2 小時前", false)).toBe("最近一次啟動 · 2 小時前");
    expect(lastLaunchLabel("2 小時前", true)).toBe("最近一次啟動 · 2 小時前 · 以崩潰結束");
  });

  it("命中的日志行只在不是会话日志时写来源", () => {
    expect(matchedLineLabel(40, "session_log")).toBe("命中的記錄行 · 第 40 行");
    expect(matchedLineLabel(40, "hs_err")).toBe(`命中的記錄行 · ${CRASH_SOURCE_LABEL.hs_err}第 40 行`);
  });

  it("启停开关读出按下去会做什么", () => {
    expect(suspectToggleLabel("Sodium", true)).toBe("停用 Sodium");
    expect(suspectToggleLabel("Sodium", false)).toBe("啟用 Sodium");
  });

  it("试跑的一轮按游戏起来了没有换后半句", () => {
    expect(trialScopeLabel(12, 4, false)).toBe("啟用 12 個模組 · 嫌疑範圍 4 個 · 正在啟動遊戲…");
    expect(trialScopeLabel(12, 4, true)).toBe("啟用 12 個模組 · 嫌疑範圍 4 個 · 遊戲正在執行");
  });
});
