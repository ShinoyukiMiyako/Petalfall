import { describe, expect, it } from "vitest";
import { ISLAND_COPY, PEEK_COPY, SIDEBAR_COPY, STARTUP_NOTICE_COPY, USAGE_NOTICE_LANGUAGE_NOTE } from "./shell";

describe("英文界面的外壳文案", () => {
  it("下载入口的名称只写有的那几段", () => {
    expect(PEEK_COPY.button(0, 0, 0)).toBe("Downloads");
    expect(PEEK_COPY.button(2, 0, 0)).toBe("Downloads, 2 in progress");
    expect(PEEK_COPY.button(0, 0, 1)).toBe("Downloads, 1 failed");
    expect(PEEK_COPY.button(3, 0, 1)).toBe("Downloads, 3 in progress, 1 failed");
    expect(PEEK_COPY.button(2, 1, 1)).toBe("Downloads, 2 in progress, 1 paused, 1 failed");
  });

  it("数量按单复数写", () => {
    expect([1, 2].map(PEEK_COPY.failed)).toEqual(["1 task failed", "2 tasks failed"]);
    expect([0, 1, 2].map(ISLAND_COPY.stageWarnings)).toEqual(["0 warnings", "1 warning", "2 warnings"]);
    expect([1, 2].map(ISLAND_COPY.taskListTitle)).toEqual(["1 download task", "2 download tasks"]);
    expect(ISLAND_COPY.labelWithOthers("Skyblock", "Running 12:03", 1)).toBe("Skyblock: Running 12:03. 1 more game session. View details");
    expect(ISLAND_COPY.labelWithOthers("Skyblock", "Running 12:03", 2)).toBe("Skyblock: Running 12:03. 2 more game sessions. View details");
  });

  it("已下载的是切换包时写明要换到的通道", () => {
    expect(SIDEBAR_COPY.settingsWithSwitch("beta")).toBe("Settings, ready to switch to Beta");
  });

  it("退回默认值的设置逐项列出，空值照实写", () => {
    const copy = STARTUP_NOTICE_COPY.configFieldsReset;
    const items = [copy.item(copy.fields["appearance.mode"], "dusk"), copy.item(copy.fields.language, "")];
    expect(copy.title(1)).toBe("1 setting is using its default for now");
    expect(copy.title(2)).toBe("2 settings are using their defaults for now");
    expect(copy.body(items)).toBe("This version doesn't recognize the saved values: Theme “dusk”, Language (empty)");
  });

  it("使用须知页写明正文只有简体中文", () => {
    expect(USAGE_NOTICE_LANGUAGE_NOTE).toBe("This notice is available in Simplified Chinese only.");
  });
});
