import { describe, expect, it } from "vitest";
import { CONFIRM_COPY } from "./notices";
import { downloadFailureCopy, downloadRefusalCopy, refusalReasonCopy, sourceSwitchedCopy, UPDATE_COPY, updateChannelLabel, updateChannelNote } from "./updater";

const [PREVIEW, BETA, STABLE] = (["dev", "beta", "stable"] as const).map(updateChannelLabel);

describe("繁体：改更新通道与重启的确认", () => {
  it("按正在下载与已下载各说一句；通道名紧跟「的」，只写版本号时两侧留空格", () => {
    expect(UPDATE_COPY.channelConfirm("stable", "1.0.0-beta.4", true, null)).toEqual({
      title: `將更新通道變更為${STABLE}？`,
      body: `正在下載的 1.0.0-beta.4 將被取消。變更後將依${STABLE}檢查更新。`,
      confirmLabel: `變更為${STABLE}`,
      cancelLabel: CONFIRM_COPY.keepDownloading,
    });
    expect(UPDATE_COPY.channelConfirm("dev", "1.0.0-beta.5", false, "beta").body).toBe(`已下載的${BETA} 1.0.0-beta.5 將被捨棄。變更後將依${PREVIEW}檢查更新。`);
  });

  it("全是下载才说下载任务", () => {
    expect(UPDATE_COPY.restartConfirm(3, 3).body).toBe("仍有 3 個下載任務。重新啟動將中斷這些任務，中斷後需要重新開始。");
    expect(UPDATE_COPY.switchRestartConfirm("beta", 2, 0)).toEqual({
      title: `重新啟動並切換至${BETA}？`,
      body: "仍有 2 個任務。重新啟動將中斷這些任務，中斷後需要重新開始。",
      confirmLabel: "重新啟動並切換",
      cancelLabel: CONFIRM_COPY.cancel,
    });
  });
});

describe("繁体：下载失败、被拒与说明行", () => {
  it("按网络种类与试过的源数说原因", () => {
    expect(downloadFailureCopy({ reason: "e", signature: false, network: "connect", sourcesTried: 1 }).summary).toBe("下載失敗：無法連線到更新伺服器");
    expect(downloadFailureCopy({ reason: "e", signature: false, network: null, sourcesTried: 3 }).summary).toBe("下載失敗：3 個下載來源均未能完成下載");
    expect(sourceSwitchedCopy({ index: 1, count: 4 })).toBe("已切換至備用下載來源（2/4）");
  });

  it("被拒的原因按种类写", () => {
    expect(UPDATE_COPY.discarded(refusalReasonCopy({ version: "1.0.0", channel: "stable", reason: "data_too_new" }))).toBe("1.0.0 無法讀取本機資料，已捨棄");
    expect(refusalReasonCopy({ version: "1.0.0", channel: "stable", reason: "preference_unsaved" })).toBe(`未能儲存更新通道，本次暫不安裝${STABLE} 1.0.0`);
    expect(downloadRefusalCopy("target_changed", "beta")).toBe(`${BETA}的版本已變更，未下載。請關閉此面板，重新檢視可切換的版本。`);
  });

  it("装上后换到偏好通道的说明行", () => {
    expect(updateChannelNote({ channel: "beta", preference: "beta", packageChannel: "stable" }, false)).toBe(`此版本屬於${BETA}，安裝後將切換至${BETA}。`);
  });
});
