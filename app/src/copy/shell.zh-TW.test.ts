import { describe, expect, it } from "vitest";
import { ISLAND_COPY, PEEK_COPY, SIDEBAR_COPY, USAGE_NOTICE_LANGUAGE_NOTE } from "./shell";

describe("繁体界面的外壳文案", () => {
  it("下载入口的名称只写有的那几段", () => {
    expect(PEEK_COPY.button(0, 0, 0)).toBe("下載任務");
    expect(PEEK_COPY.button(3, 0, 1)).toBe("下載任務，3 個進行中，1 個任務失敗");
    expect(PEEK_COPY.button(2, 1, 0)).toBe("下載任務，2 個進行中，1 個已暫停");
  });

  it("只有下载任务时列表标题写任务数", () => {
    expect(ISLAND_COPY.taskListTitle(3)).toBe("3 個下載任務");
  });

  it("已下载的是切换包时写明要换到的通道", () => {
    expect(SIDEBAR_COPY.settingsWithSwitch("beta")).toBe("設定，等待切換至測試版");
  });

  it("使用须知页写明正文只有简体中文", () => {
    expect(USAGE_NOTICE_LANGUAGE_NOTE).toBe("本須知僅提供簡體中文版本。");
  });
});
