import { describe, expect, it } from "vitest";
import { CRASH_SOURCE_LABEL } from "../../copy/crash";
import { BISECT_COPY, lastLaunchLabel, LOGS_COPY, matchedLineLabel, suspectToggleLabel, trialScopeLabel } from "./logs-copy";

describe("日志与崩溃诊断的英文挑句", () => {
  it("最近一次启动以崩溃结束时多写一段", () => {
    expect(lastLaunchLabel("2 hours ago", false)).toBe("Last launch · 2 hours ago");
    expect(lastLaunchLabel("2 hours ago", true)).toBe("Last launch · 2 hours ago · Crashed");
  });

  it("命中的日志行只在不是会话日志时写来源", () => {
    expect(matchedLineLabel(40, "session_log")).toBe("Matched log line · Line 40");
    expect(matchedLineLabel(40, "crash_report")).toBe(`Matched log line · ${CRASH_SOURCE_LABEL.crash_report}, line 40`);
  });

  it("启停开关读出按下去会做什么", () => {
    expect(suspectToggleLabel("Sodium", true)).toBe("Disable Sodium");
    expect(suspectToggleLabel("Sodium", false)).toBe("Enable Sodium");
  });

  it("试跑的一轮按游戏起来了没有换后半句，一个 Mod 用单数", () => {
    expect(trialScopeLabel(1, 1, false)).toBe("1 mod enabled · 1 suspected · Starting the game…");
    expect(trialScopeLabel(12, 4, true)).toBe("12 mods enabled · 4 suspected · Game running");
  });

  it("变更历史的「等 n 个文件」写成另外几个，不把写了名字的算进去", () => {
    expect(LOGS_COPY.installMany("Sodium", 2)).toBe("Installed Sodium and 1 other file");
    expect(LOGS_COPY.removeMany("Sodium", 4)).toBe("Removed Sodium and 3 other files");
  });

  it("排查的时长只有一轮时不写 1 times", () => {
    expect(BISECT_COPY.confirmDuration(1)).toBe("About 1 round expected, taking roughly as long as launching the game once. Testing can be stopped at any time.");
    expect(BISECT_COPY.confirmDuration(9)).toBe("About 9 rounds expected, taking roughly as long as launching the game 9 times. Testing can be stopped at any time.");
  });
});
