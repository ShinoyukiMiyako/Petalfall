// 英文界面的下载任务页：元信息行与总览副行由几段拼成，大小还不知道、数量为 1 时各有单独的写法。
import { expect, it } from "vitest";
import type { Task } from "../../domain/types";
import { newTask } from "../../state/tasks";
import { TASKS_COPY } from "./copy";
import { bucketTasks, overviewOf, overviewRemaining, rowMeta, subtitleOf } from "./model";

const T0 = 1_730_000_000_000;
const MB = 1024 * 1024;

const running = (overrides: Partial<Task>): Task => ({
  ...newTask({ gameDir: "D:/Games/.minecraft", id: "r", kind: "java", title: "Download Java 21", detail: "", instanceId: null, spec: { command: "install_java", args: { requiredMajor: 21 } } }, T0),
  status: "running",
  ...overrides,
});
const ctx = (bytes: number, speed: number) => ({ queuePosition: null, etaSpeed: speed, speed, bytes, now: T0 });

it("运行中的元信息：总大小未知时说明还不知道，不写成「已下 / 大小未知」", () => {
  expect(rowMeta(running({ bytes: 3 * MB, totalBytes: null, speedBps: MB }), ctx(3 * MB, MB))).toEqual({ left: "3.0 MB · total size not known yet", right: "1.0 MB/s", danger: false });
  expect(rowMeta(running({ bytes: 0, totalBytes: null, speedBps: 0 }), ctx(0, 0))).toEqual({ left: "Size not known yet", right: "Waiting for data", danger: false });
  expect(rowMeta(running({ bytes: 120 * MB, totalBytes: 612 * MB, speedBps: 4 * MB }), ctx(120 * MB, 4 * MB))).toEqual({ left: "120 MB / 612 MB", right: "4.0 MB/s · about 3 min", danger: false });
});

it("结束的任务单独一段写结束时刻，首字母大写", () => {
  const finishedAt = T0 - 30 * 3600 * 1000;
  expect(rowMeta(running({ status: "cancelled", progress: 0.25, finishedAt }), ctx(0, 0)).right).toBe("Yesterday");
});

it("页头副标题与总览副行", () => {
  const buckets = bucketTasks([running({ bytes: 120 * MB, totalBytes: 612 * MB, speedBps: 4 * MB })]);
  expect(subtitleOf(buckets)).toBe("1 downloading, 0 queued · up to 3 at a time");
  expect(overviewRemaining(overviewOf(buckets), 120 * MB, 4 * MB)).toBe("492 MB left · about 3 min");
});

it("排队说明按单复数写", () => {
  expect([1, 4].map(TASKS_COPY.lanes.queued)).toEqual(["1 more queued, starting when a slot frees up", "4 more queued, starting in order as slots free up"]);
});
