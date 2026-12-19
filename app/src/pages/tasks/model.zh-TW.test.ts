// 繁体界面的下载任务页：元信息行、总览副行与取消、完成的写法。
import { expect, it } from "vitest";
import type { Task } from "../../domain/types";
import { newTask } from "../../state/tasks";
import { TASKS_COPY } from "./copy";
import { durationText, etaText, rowMeta } from "./model";

const T0 = 1_730_000_000_000;
const MB = 1024 * 1024;

const task = (overrides: Partial<Task>): Task => ({
  ...newTask({ gameDir: "D:/Games/.minecraft", id: "r", kind: "java", title: "下載 Java 21", detail: "", instanceId: null, spec: { command: "install_java", args: { requiredMajor: 21 } } }, T0),
  ...overrides,
});
const ctx = { queuePosition: null, etaSpeed: 0, speed: 4 * MB, bytes: 3 * MB, now: T0 };

it("元信息：总大小未知、取消时的进度、完成的用时", () => {
  expect(rowMeta(task({ status: "running", bytes: 3 * MB, totalBytes: null, speedBps: 4 * MB }), ctx)).toEqual({ left: "3.0 MB / 大小未定", right: "4.0 MB/s", danger: false });
  expect(rowMeta(task({ status: "cancelled", progress: 0.45, finishedAt: T0 }), ctx).left).toBe("於 45% 時取消");
  expect(rowMeta(task({ status: "done", startedAt: T0, finishedAt: T0 + 3_000, doneBytes: MB, transferredBytes: 0 }), ctx).left).toBe("檔案已就緒 · 耗時 3 秒");
});

it("剩余时间与用时", () => {
  expect([0, 41, 123, 4000].map(etaText)).toEqual(["即將完成", "約 45 秒", "約 3 分鐘", "超過 1 小時"]);
  expect(durationText(20_000)).toBe("20 秒");
});

it("读屏名：标题以字母或数字结尾时与后面的汉字隔一个空格", () => {
  expect(TASKS_COPY.row.progressLabel("下載 Java 21")).toBe("下載 Java 21 的進度");
  expect(TASKS_COPY.row.tileLabel("模組", "已完成")).toBe("模組，已完成");
});
