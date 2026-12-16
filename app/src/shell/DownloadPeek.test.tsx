// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { CONFIRM_COPY } from "../copy/flows";
import type { InstanceSummary } from "../domain/adapt";
import type { Task } from "../domain/types";
import type { LauncherState } from "../state/store";
import { allPaused, SUBSCRIBE_SIGNED_COMMAND } from "../state/tasks";
import { PEEK_COPY } from "../copy/shell";
import { formatSpeed, percent } from "../domain/format";
import { cancelTaskConfirm, entryLabel, overallProgress, overallTrack, peekRows, ROW_STATE_WIDEST } from "./DownloadPeek";

function task(id: string, patch: Partial<Task> = {}): Task {
  return {
    id,
    kind: "mod",
    title: `安装 ${id}`,
    detail: "",
    instanceId: null,
    status: "running",
    progress: 0,
    bytes: 0,
    totalBytes: null,
    doneBytes: 0,
    transferredBytes: 0,
    batchTransferred: 0,
    batchFiles: 0,
    batchId: null,
    phase: null,
    speedBps: 0,
    startedAt: null,
    pausedMs: 0,
    pausedAt: null,
    attempt: 1,
    error: null,
    createdAt: 0,
    finishedAt: null,
    spec: { command: "install_resource", args: { id } },
    gameDir: "D:/Games/.minecraft",
    ...patch,
  };
}

function stateWith(instances: Pick<InstanceSummary, "id" | "name">[]): LauncherState {
  return { instances } as unknown as LauncherState;
}

describe("下载入口的总进度", () => {
  it("按声明大小加权：大文件的进度占大头", () => {
    const tasks = [task("a", { totalBytes: 300, progress: 1 }), task("b", { totalBytes: 100, progress: 0 })];
    expect(overallProgress(tasks)).toBe(0.75);
  });

  it("大小未知的任务不参与加权；全都未知时为 null", () => {
    expect(overallProgress([task("a", { totalBytes: 200, progress: 0.5 }), task("b", { totalBytes: null, progress: 0.9 })])).toBe(0.5);
    expect(overallProgress([task("a", { totalBytes: null, progress: 0.9 })])).toBeNull();
  });

  it("已结束的任务不算", () => {
    expect(overallProgress([task("a", { status: "done", totalBytes: 100, progress: 1 }), task("b", { totalBytes: 100, progress: 0.2 })])).toBeCloseTo(0.2);
  });

  it("环的标识：只随活动任务的集合与各自的批次变，进度与队列顺序变化不换标识", () => {
    const a = task("a", { totalBytes: 300, batchFiles: 3, progress: 0.2 });
    const b = task("b", { status: "queued" });
    const base = overallTrack([a, b]);
    expect(overallTrack([{ ...a, progress: 0.9 }, b])).toBe(base);
    expect(overallTrack([b, a])).toBe(base);
    expect(overallTrack([a, b, task("c", { status: "done" })])).toBe(base);
    expect(overallTrack([a])).not.toBe(base);
    expect(overallTrack([a, b, task("d")])).not.toBe(base);
    expect(overallTrack([{ ...a, totalBytes: 900, batchFiles: 40 }, b])).not.toBe(base);
  });

  it("环的标识：分步任务换批次也变，并行时加权值往下走，环跟得下来", () => {
    const plan = ["metadata", "downloads", "template"] as const;
    const metadata = task("a", { totalBytes: 60, batchFiles: 1, progress: 0.02, phase: { plan, index: 0, batch: { id: null, total: 1, totalBytes: 60 }, fraction: 0.5 } });
    const downloads = task("a", { totalBytes: 900, batchFiles: 3000, progress: 0.04, phase: { plan, index: 1, batch: { id: null, total: 3000, totalBytes: 900 }, fraction: 0.01 } });
    const other = task("b", { totalBytes: 100, progress: 1 });
    // 另一个任务已经下完：分步任务的批次从 60 变成 900，它在加权里的份额变大，总进度从 0.6325 掉到 0.136
    expect(overallProgress([metadata, other])).toBeCloseTo(0.6325);
    expect(overallProgress([downloads, other])).toBeCloseTo(0.136);
    expect(overallTrack([downloads, other])).not.toBe(overallTrack([metadata, other]));
  });

  it("环的标识：同一批号的总量途中变大时不变，并行时加权值往下走，环停在原处不退", () => {
    const early = task("a", { totalBytes: 100, batchFiles: 10, batchId: 0, progress: 0.5 });
    const grown = task("a", { totalBytes: 900, batchFiles: 3000, batchId: 0, progress: 0.5 });
    const other = task("b", { totalBytes: 100, progress: 1 });
    // 后开工的下载并进同一批：这个任务的权重从 100 变成 900，总进度从 0.75 掉到 0.55
    expect(overallProgress([early, other])).toBeCloseTo(0.75);
    expect(overallProgress([grown, other])).toBeCloseTo(0.55);
    expect(overallTrack([grown, other])).toBe(overallTrack([early, other]));
  });
});

describe("快览的列表与失败点", () => {
  it("运行中在前、排队在后，各自保持队列顺序，已结束的不列", () => {
    const tasks = [task("q1", { status: "queued" }), task("r1"), task("d1", { status: "done" }), task("q2", { status: "queued" }), task("r2")];
    expect(peekRows(tasks).map((t) => t.id)).toEqual(["r1", "r2", "q1", "q2"]);
  });

  it("刚完成、还在收尾的任务仍按运行中排在原来的位置；收尾只留已完成的，失败的不留", () => {
    const tasks = [task("r1"), task("d1", { status: "done" }), task("q1", { status: "queued" }), task("r2"), task("f1", { status: "failed" }), task("d2", { status: "done" })];
    expect(peekRows(tasks, new Set(["d1", "f1"])).map((t) => t.id)).toEqual(["r1", "d1", "r2", "q1"]);
  });

  it("暂停着的留在运行组里原来的位置；开始了的全都暂停着时入口才换色调", () => {
    const tasks = [task("r1"), task("q1", { status: "queued" }), task("p1", { status: "paused" })];
    expect(peekRows(tasks).map((t) => t.id)).toEqual(["r1", "p1", "q1"]);
    expect(allPaused(tasks)).toBe(false);
    expect(allPaused([task("p1", { status: "paused" }), task("q1", { status: "queued" })])).toBe(true);
    expect(allPaused([task("q1", { status: "queued" })])).toBe(false);
  });

  it("入口名称并入计数与失败数", () => {
    expect(PEEK_COPY.button(0, 0, 0)).toBe("下载任务");
    expect(PEEK_COPY.button(2, 0, 1)).toBe("下载任务，2 个进行中，1 个任务失败");
  });

  it("入口名称把暂停着的单列，不算作进行中；已结束的不算", () => {
    const tasks = [task("r1"), task("q1", { status: "queued" }), task("p1", { status: "paused" }), task("d1", { status: "done" })];
    expect(entryLabel(tasks, 1)).toBe("下载任务，2 个进行中，1 个已暂停，1 个任务失败");
    expect(entryLabel([task("p1", { status: "paused" }), task("p2", { status: "paused" })], 0)).toBe("下载任务，2 个已暂停");
    expect(entryLabel([], 0)).toBe("下载任务");
  });
});

/** 速度文字拆成数字与单位：「1.2 MB/s」为 ["1.2", "MB/s"]。 */
function splitSpeed(text: string): [string, string] {
  const m = /^(\d+(?:\.\d)?) ((?:[KMG])?B\/s)$/.exec(text);
  if (m === null) throw new Error(`速度文字的格式不认识：${text}`);
  return [m[1], m[2]];
}

describe("快览行状态文字的留宽字样", () => {
  it("每个单位下写得出的速度都不长于该单位的四位整数，满格的百分数也不长于留宽用的那个", () => {
    const KB = 1024;
    // 进位边界：99.95 起写成三位整数，四舍五入够 1024 就进到下一个单位；字节数不到 1 KB 时原样写（上报的速度是整数）
    const edges = [0, 1, 999, 1023, KB, 99.94 * KB, 99.96 * KB, 1023.4 * KB, 1023.6 * KB, 1023.4 * KB ** 2, 1023.4 * KB ** 3, KB ** 4 - 1];
    const random = Array.from({ length: 300 }, () => Math.floor(2 ** (Math.random() * 40)));
    for (const bps of [...edges, ...random]) {
      const [digits, unit] = splitSpeed(formatSpeed(bps));
      expect(digits.length, `${bps} 写成 ${formatSpeed(bps)}`).toBeLessThanOrEqual(4);
      expect(ROW_STATE_WIDEST).toContain(PEEK_COPY.progress(percent(1), `1023 ${unit}`));
    }
    for (const p of [0, 0.004, 0.096, 0.5, 0.994, 1, Math.random()]) expect(percent(p).length).toBeLessThanOrEqual(percent(1).length);
  });

  it("排队中的状态词也在留宽字样里：从排队轮到运行时这一格不变宽", () => {
    expect(ROW_STATE_WIDEST).toContain(PEEK_COPY.queued);
  });

  it("暂停着的写法也在留宽字样里：暂停、继续时这一格不变宽", () => {
    expect(ROW_STATE_WIDEST).toContain(PEEK_COPY.progress(percent(1), PEEK_COPY.paused));
  });
});

describe("取消任务前的确认", () => {
  it("排队中的任务与运行中的装 Mod 直接取消", () => {
    const state = stateWith([]);
    expect(cancelTaskConfirm(state, task("q", { status: "queued", kind: "game", instanceId: "新实例" }))).toBeNull();
    expect(cancelTaskConfirm(state, task("m", { kind: "mod", instanceId: "生存" }))).toBeNull();
  });

  it("运行中的新建与导入：取消后实例会被删除，取消键是「继续下载」", () => {
    const state = stateWith([{ id: "整合包", name: "整合包" }]);
    const create = task("c", { kind: "game", title: "安装 1.21.1", instanceId: "新实例" });
    expect(cancelTaskConfirm(state, create)).toEqual({ ...CONFIRM_COPY.cancelCreate("安装 1.21.1", "新实例"), cancelLabel: CONFIRM_COPY.keepDownloading, tone: "danger" });
    const foreign = task("f", { kind: "modpack", title: "从 PCL 导入 整合包", instanceId: "整合包", spec: { command: "import_foreign_instance", args: {} } });
    expect(cancelTaskConfirm(state, foreign)?.body).toBe(CONFIRM_COPY.cancelCreate("从 PCL 导入 整合包", "整合包").body);
  });

  it("运行中的整合包导入与首次订阅：另写明已下载的文件会保留，再次安装时无需重新下载", () => {
    const state = stateWith([{ id: "整合包", name: "整合包" }]);
    const pack = task("p", { kind: "modpack", title: "导入整合包 X", instanceId: "整合包", spec: { command: "install_modpack", args: {} } });
    expect(cancelTaskConfirm(state, pack)).toEqual({ ...CONFIRM_COPY.cancelImport("导入整合包 X", "整合包"), cancelLabel: CONFIRM_COPY.keepDownloading, tone: "danger" });
    expect(cancelTaskConfirm(state, pack)?.body).toBe("「整合包」尚未安装完成，取消后此实例将被删除。已下载的文件将保留 7 天，期间再次安装此整合包时无需重新下载。");
    const subscribe = task("s", { kind: "modpack", title: "订阅整合包 X", instanceId: "整合包", spec: { command: SUBSCRIBE_SIGNED_COMMAND, args: {} } });
    expect(cancelTaskConfirm(state, subscribe)?.body).toBe(CONFIRM_COPY.cancelImport("订阅整合包 X", "整合包").body);
  });

  it("运行中的修复：说明实例会停在文件不完整的状态", () => {
    const state = stateWith([{ id: "生存", name: "生存" }]);
    expect(cancelTaskConfirm(state, task("r", { kind: "repair", title: "补全", instanceId: "生存" }))?.body).toBe(CONFIRM_COPY.cancelRepair("补全", "生存").body);
  });

  it("新建、修复任务没有目标实例是状态坏了，直接抛错", () => {
    expect(() => cancelTaskConfirm(stateWith([]), task("c", { kind: "game", instanceId: null }))).toThrow("没有目标实例");
  });

  describe("整合包的就地更新与导入同属 modpack 类别，按命令分开说", () => {
    const state = stateWith([{ id: "fo", name: "优化包" }]);
    const syncTask = (command: string, args: Record<string, unknown>, title: string) =>
      task("s", { kind: "modpack", title, instanceId: "fo", spec: { command, args: { id: "fo", ...args } } });

    it("运行中的更新：说明替换开始后会做完，不说实例会被删除，取消键是「继续下载」", () => {
      const update = syncTask("update_modpack", { versionId: "fo-650", planDigest: "d", confirmed: [], choices: { keep_missing: [] } }, "更新整合包 FO");
      expect(cancelTaskConfirm(state, update)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("更新整合包 FO", "优化包"), cancelLabel: CONFIRM_COPY.keepDownloading, tone: "danger" });
      expect(cancelTaskConfirm(state, update)?.body).toBe("开始替换文件之前取消，「优化包」将保持原样。替换一旦开始，将完成后再结束。");
    });

    it("运行中的回滚：同一句说明，只从备份放回文件，取消键是「不取消」", () => {
      const rollback = syncTask("rollback_modpack", { backupId: "b1", allowUnlisted: false }, "回滚整合包 FO");
      expect(cancelTaskConfirm(state, rollback)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("回滚整合包 FO", "优化包"), cancelLabel: CONFIRM_COPY.keepTasks, tone: "danger" });
    });

    it("中断后的收尾：只照日志把文件挪到位、不下载，两个方向的取消键都是「不取消」", () => {
      const complete = syncTask("finish_modpack_update", { mode: "complete" }, "继续整合包 FO 中断的操作");
      const revert = syncTask("finish_modpack_update", { mode: "revert" }, "回到整合包 FO 中断前的版本");
      expect(cancelTaskConfirm(state, complete)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("继续整合包 FO 中断的操作", "优化包"), cancelLabel: CONFIRM_COPY.keepTasks, tone: "danger" });
      expect(cancelTaskConfirm(state, revert)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("回到整合包 FO 中断前的版本", "优化包"), cancelLabel: CONFIRM_COPY.keepTasks, tone: "danger" });
    });

    it("中断的回滚回到中断前：进度算更新，取消键仍是「不取消」", () => {
      const revert = syncTask("finish_modpack_update", { mode: "revert", pendingKind: "rollback" }, "回到整合包 FO 中断前的版本");
      expect(cancelTaskConfirm(state, revert)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("回到整合包 FO 中断前的版本", "优化包"), cancelLabel: CONFIRM_COPY.keepTasks, tone: "danger" });
    });

    it("中断的改用配置回到中断前：同样只从备份放回文件，取消键是「不取消」", () => {
      const revert = syncTask("finish_modpack_update", { mode: "revert", pendingKind: "adopt" }, "回到改用整合包 FO 的配置之前");
      expect(cancelTaskConfirm(state, revert)).toEqual({ ...CONFIRM_COPY.cancelModpackUpdate("回到改用整合包 FO 的配置之前", "优化包"), cancelLabel: CONFIRM_COPY.keepTasks, tone: "danger" });
    });

    it("排队中的更新直接取消；导入整合包仍写「将被删除」", () => {
      expect(cancelTaskConfirm(state, { ...syncTask("rollback_modpack", { backupId: "b1", allowUnlisted: false }, "回滚整合包 FO"), status: "queued" })).toBeNull();
      const importing = task("p", { kind: "modpack", title: "导入整合包 FO", instanceId: "fo", spec: { command: "install_modpack", args: { id: "fo" } } });
      expect(cancelTaskConfirm(state, importing)?.body).toBe("「优化包」尚未安装完成，取消后此实例将被删除。已下载的文件将保留 7 天，期间再次安装此整合包时无需重新下载。");
    });
  });
});
