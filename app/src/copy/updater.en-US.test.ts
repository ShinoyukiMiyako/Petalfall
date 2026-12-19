import { describe, expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { CONFIRM_COPY } from "./notices";
import { downloadFailureCopy, downloadRefusalCopy, refusalReasonCopy, sourceSwitchedCopy, UPDATE_COPY, updateChannelLabel, updateChannelNote, updateFoundToastBody } from "./updater";

const [PREVIEW, BETA, STABLE] = (["dev", "beta", "stable"] as const).map(updateChannelLabel);

describe("英文：改更新通道的确认", () => {
  it("按正在下载与已下载各说一句，切换包在版本前写出它所属的通道", () => {
    expect(UPDATE_COPY.channelConfirm("stable", "1.0.0-beta.4", true, null)).toEqual({
      title: `Change the update channel to ${STABLE}?`,
      body: `The download of 1.0.0-beta.4 will be canceled. After the change, ${APP_NAME_EN} will check for ${STABLE} updates.`,
      confirmLabel: `Change to ${STABLE}`,
      cancelLabel: CONFIRM_COPY.keepDownloading,
    });
    expect(UPDATE_COPY.channelConfirm("dev", "1.0.0-beta.5", false, "beta")).toEqual({
      title: `Change the update channel to ${PREVIEW}?`,
      body: `The downloaded ${BETA} 1.0.0-beta.5 will be discarded. After the change, ${APP_NAME_EN} will check for ${PREVIEW} updates.`,
      confirmLabel: `Change to ${PREVIEW}`,
      cancelLabel: CONFIRM_COPY.cancel,
    });
  });
});

describe("英文：还有任务时重启的确认", () => {
  it("全是下载才说下载，一个与多个的说法不同", () => {
    expect(UPDATE_COPY.restartConfirm(1, 1)).toEqual({
      title: "Restart and install the update?",
      body: "1 download is still in progress. Restarting will interrupt it, and it will have to start over.",
      confirmLabel: "Restart and install",
      cancelLabel: CONFIRM_COPY.keepDownloading,
    });
    expect(UPDATE_COPY.restartConfirm(3, 3).body).toBe("3 downloads are still in progress. Restarting will interrupt them, and they will have to start over.");
    expect(UPDATE_COPY.restartConfirm(3, 1).body).toBe("3 tasks are still in progress. Restarting will interrupt them, and they will have to start over.");
  });

  it("切换包换标题与确认键，没有下载时取消键不说继续下载", () => {
    expect(UPDATE_COPY.switchRestartConfirm("beta", 1, 0)).toEqual({
      title: `Restart and switch to ${BETA}?`,
      body: "1 task is still in progress. Restarting will interrupt it, and it will have to start over.",
      confirmLabel: "Restart and switch",
      cancelLabel: CONFIRM_COPY.cancel,
    });
  });
});

describe("英文：下载失败与被拒", () => {
  it("原因接在冒号后面，小写开头；后端原文另放", () => {
    expect(downloadFailureCopy({ reason: "e", signature: false, network: "connect", sourcesTried: 1 })).toEqual({ summary: "Download failed: couldn't connect to the update server", raw: "e" });
    expect(downloadFailureCopy({ reason: "e", signature: false, network: "timeout", sourcesTried: 4 })).toEqual({ summary: "Download failed: none of the download sources responded", raw: "e" });
    expect(downloadFailureCopy({ reason: "e", signature: false, network: null, sourcesTried: 2 })).toEqual({ summary: "Download failed: tried 2 download sources, but none could complete the download", raw: "e" });
    expect(downloadFailureCopy({ reason: "e", signature: true, network: null, sourcesTried: 2 })).toEqual({
      summary: "Download failed: the update package failed signature verification, so it was discarded and won't be installed",
      raw: null,
    });
  });

  it("检查更新失败时同一种原因作主句，大写开头", () => {
    expect(UPDATE_COPY.networkFailed.connect).toBe("Couldn't connect to the update server");
  });

  it("被拒的原因按种类写，刚下好就被拒时接上已丢弃", () => {
    expect(UPDATE_COPY.discarded(refusalReasonCopy({ version: "1.0.0", channel: "stable", reason: "data_too_new" }))).toBe("1.0.0 can't read the data on this computer, so it was discarded");
    expect(refusalReasonCopy({ version: "1.0.0", channel: "stable", reason: "preference_unsaved" })).toBe(`Couldn't save the update channel, so ${STABLE} 1.0.0 won't be installed this time`);
    expect(downloadRefusalCopy("below_floor", "stable")).toBe(`The ${STABLE} update source isn't in sync yet, so nothing was downloaded. Try again later.`);
  });

  it("换源的说法写第几个、共几个", () => {
    expect(sourceSwitchedCopy({ index: 1, count: 4 })).toBe("Switched to a backup download source (2/4)");
  });
});

describe("英文：跨通道更新的说明行与通知", () => {
  it("换到偏好通道、仍按偏好收更新、包已丢弃各说一句", () => {
    const switches = { channel: "beta", preference: "beta", packageChannel: "stable" } as const;
    const keeps = { channel: "stable", preference: "beta", packageChannel: "dev" } as const;
    expect(updateChannelNote(switches, false)).toBe(`This is a ${BETA} version. Installing it will switch you to ${BETA}.`);
    expect(updateChannelNote(switches, true)).toBe(`This is a ${BETA} version. It wasn't installed, so you haven't been switched to ${BETA}.`);
    expect(updateChannelNote(keeps, false)).toBe(`This is a ${STABLE} version. After installing it, you'll still get ${BETA} updates.`);
    expect(updateFoundToastBody(switches)).toBe(`Installing it will switch you to ${BETA}`);
  });
});
