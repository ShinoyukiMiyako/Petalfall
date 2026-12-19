// 任务文案挑句子的逻辑在英文界面下给出的句子：单复数、几个名字的连写、按状态与种类换句子，以及改名时认旧语言写下的详情。
import { describe, expect, it } from "vitest";
import { IpcError } from "../ipc/errors";
import { APP_NAME_EN } from "../lib/app-info";
import { errorRecord, errorText } from "../state/errors";
import { cloneBlockerReason, moveBlockerReason, TASK_INTERRUPTED_CODE, TASK_TEXT, TASK_TOAST, taskFailureReason, taskPhaseText, taskStatusLabel, upgradeBlockerReason } from "./tasks";

describe("任务行", () => {
  it("本地读写的任务不说 Downloading，分步按长短两种写法", () => {
    expect(taskStatusLabel({ kind: "world_restore", status: "running" })).toBe("Restoring");
    expect(taskStatusLabel({ kind: "mod", status: "running" })).toBe("Downloading");
    expect(taskPhaseText({ plan: ["metadata", "downloads"], index: 1 }, "long")).toBe("Step 2 of 2: Downloading files");
    expect(taskPhaseText({ plan: ["metadata", "downloads"], index: 1 }, "short")).toBe("Downloading files · Step 2/2");
  });

  it("改名时换掉详情里的实例名，用简体界面写下的旧详情也认得", () => {
    expect(TASK_TEXT.renamedDetail(TASK_TEXT.installDetail("Survival", 1), "Survival", "Hardcore")).toBe("To “Hardcore”, with 1 dependency");
    expect(TASK_TEXT.renamedDetail("到「Survival」，含 3 个前置", "Survival", "Hardcore")).toBe("到「Hardcore」，含 3 个前置");
    expect(TASK_TEXT.renamedDetail("1.21.1 · Fabric 0.16.10", "1.21.1", "Hardcore")).toBe("1.21.1 · Fabric 0.16.10");
  });
});

describe("拦截原因", () => {
  it("依赖它的实例：一个、两个与更多时的写法", () => {
    const dependents = (names: string[]) => moveBlockerReason({ kind: "has_dependents", dependents: names });
    expect(dependents(["a"])).toBe("The instance “a” depends on this one. Move or delete it first");
    expect(dependents(["a", "b"])).toBe("The instances “a” and “b” depend on this one. Move or delete them first");
    expect(dependents(["a", "b", "c", "d"])).toBe("The instances “a”, “b”, and 2 more depend on this one. Move or delete them first");
    expect(upgradeBlockerReason({ kind: "has_dependents", dependents: ["a", "b", "c"] })).toBe("The instances “a”, “b”, and “c” depend on this one, so it can't be upgraded");
  });

  it("几个基底各有冲突时逐个写成整句", () => {
    const base = { id: "1.21.1", path: "D:\\mc\\versions\\1.21.1", reason: "missing_json" as const, listed: true };
    const blocked = "The folder D:\\mc\\versions\\1.21.1 in the target game directory has the same name as “1.21.1”, a version this instance depends on, but it has no version JSON, so that version can't be placed there";
    expect(moveBlockerReason({ kind: "base_conflict", bases: ["1.21.1"], conflicts: [{ ...base, dependents: ["a"] }, { ...base, dependents: [] }] })).toBe(
      [
        `${blocked}. The instance “a” in the target game directory runs on that folder, so it can't be replaced. Move to a different game directory instead`,
        `${blocked}. That version is shown in the target game directory's Library. Switch there and rename or delete it, then move again`,
      ].join(". "),
    );
  });

  it("空间不足写出需要与剩余的大小", () => {
    expect(cloneBlockerReason({ kind: "insufficient_space", needed: 2 * 1024 ** 3, available: 512 * 1024 ** 2 })).toBe("Not enough disk space: 2.0 GB needed, 512 MB free");
  });
});

describe("任务失败原因", () => {
  it("手动下载的文件数按单复数写", () => {
    const blocked = (count: number) => taskFailureReason({ code: "distribution_blocked", message: "", blocked_files: Array.from({ length: count }, (_, i) => ({ project_id: i, file_id: i, file_name: "a.jar", web_url: "", destination: "mods/a.jar", sha1: null, fingerprint: 0, size: null })) });
    expect(blocked(1)).toBe("1 file has to be downloaded manually from the CurseForge website");
    expect(blocked(3)).toBe("3 files have to be downloaded manually from the CurseForge website");
  });

  it("归了类的给统一说法，其余是记录失败时按错误码与细节写好的正文", () => {
    expect(taskFailureReason({ code: TASK_INTERRUPTED_CODE, message: "" })).toBe(`Interrupted when ${APP_NAME_EN} closed`);
    const error = new IpcError("download_failed", "下载失败", { status: 503 });
    expect(taskFailureReason(errorRecord(error))).toBe(errorText(error));
  });
});

describe("任务通知", () => {
  it("失败标题把任务标题接成一句", () => {
    expect(TASK_TOAST.failed(TASK_TEXT.installTitle("Sodium"), "x").title).toBe("Couldn't install Sodium");
    expect(TASK_TOAST.repairFailed(TASK_TEXT.repairTitle("Survival"), "x").title).toBe("Couldn't download missing files for “Survival”");
  });

  it("几个下载失败：原因相同时照写，不同时不挑一条代表全部", () => {
    expect(TASK_TOAST.failedMany(2, ["Network connection failed", "Network connection failed"])).toEqual({ title: "2 downloads failed", body: "Network connection failed" });
    expect(TASK_TOAST.failedMany(2, ["a", "b"]).body).toBe("They failed for different reasons");
  });

  it("装好资源包、光影、数据包：换下旧文件时说明去向，光影没在用时不说成当前光影", () => {
    expect(TASK_TOAST.resourcePack("X", { replaced: ["old.zip"], active: false })).toEqual({
      title: "Updated resource pack X",
      body: "Enable it on the instance's Resources tab. The old file was moved to the Recycle Bin",
    });
    expect(TASK_TOAST.shader("X", "Survival", { replaced: [], active: false }).body).toBe("Added to “Survival”. Select it in the shader pack list in the game");
    expect(TASK_TOAST.shader("X", "Survival", { replaced: ["old.zip"], active: true })).toEqual({
      title: "Updated shader pack X",
      body: "It's the active shader pack in “Survival”. The old file was moved to the Recycle Bin",
    });
  });

  it("落地时目录已换：写清没做的事", () => {
    expect(TASK_TOAST.readyElsewhere("Survival", "D:\\mc", true, true).body).toBe(
      "This instance is in the game directory D:\\mc, which is no longer the current one, so its cover wasn't set and it wasn't pinned to the sidebar. Switch back to it to launch the instance",
    );
    expect(TASK_TOAST.repairedElsewhere("Survival", "D:\\mc", true, false)).toEqual({
      title: "The loader for “Survival” was reinstalled",
      body: "This instance is in the game directory D:\\mc. Switch back to it to launch the instance",
    });
  });

  it("移动后有两项没跟过去：各写成整句，原因接在没做成的那件事后面", () => {
    const items = [
      { kind: "world_backups", reason: "a" },
      { kind: "config", reason: "b" },
    ] as const;
    expect(TASK_TOAST.moveFollowUps("Survival", items)).toEqual({
      title: "“Survival” was moved, but 2 items need attention",
      body: `World backups couldn't be moved with the instance: a. ${APP_NAME_EN} will save its settings again the next time it opens. They couldn't be saved this time: b`,
    });
  });

  it("整合包更新后有没处理的文件：另起一句接在正文后面", () => {
    expect(TASK_TOAST.modpackBodyWithUnlinked(TASK_TOAST.modpackUpdated("Survival", "1.2.0").body, "2 files didn't match the records and were left unchanged")).toBe(
      "“Survival” is now on 1.2.0. 2 files didn't match the records and were left unchanged",
    );
  });

  it("升级结果只有第一项带 mod，按单复数写", () => {
    const body = (migrated: number, disabled: number, failed: number) => TASK_TOAST.upgraded("Survival", "1.21.1", migrated, disabled, failed).body;
    expect(body(3, 2, 1)).toBe("3 mods updated, 2 disabled, 1 failed to update");
    expect(body(0, 0, 1)).toBe("1 mod failed to update");
    expect(body(0, 0, 0)).toBe("No mods needed changes");
  });
});
