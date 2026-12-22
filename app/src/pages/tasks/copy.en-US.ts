// 下载任务页文案的英文译表。任务标题是以动词开头的短语（「Install Sodium」），读屏名把它放在冒号后面，不接进句子里。
// 剩余时间接在速度或剩余大小后面，用小写开头。

import { MAX_PARALLEL_TASKS } from "../../domain/limits";
import type { Copy } from "../../lib/i18n";
import { THROUGHPUT_SAMPLES } from "./constants";
import type * as zh from "./copy.zh-CN";

export const TASKS_COPY = {
  subtitleActive: (downloading, queued) => `${downloading} downloading, ${queued} queued · up to ${MAX_PARALLEL_TASKS} at a time`,
  subtitlePaused: (downloading, paused, queued) => `${downloading} downloading, ${paused} paused, ${queued} queued · up to ${MAX_PARALLEL_TASKS} at a time`,
  subtitleLocal: (running) => `${running} in progress · up to ${MAX_PARALLEL_TASKS} at a time`,
  subtitleIdle: "Nothing in the queue · New instances, mods, and modpacks are queued here",
  cancelAll: "Cancel all",
  clearFinished: (count) => (count > 0 ? `Clear finished (${count})` : "Clear finished"),

  flow: {
    ringLabel: "Overall progress of active tasks",
    ringEmpty: { idle: "No downloads in progress", unknown: "Task sizes aren't known yet, so there's no overall progress" },
    running: "Current total speed",
    waiting: "Waiting to start",
    paused: "Downloads paused",
    idle: "No tasks in progress",
    remaining: (bytes, eta) => `${bytes} left · ${eta}`,
    idleSub: "Speed will be charted here once a task starts",
    downloaded: "Downloaded",
    processed: "Processed",
    batchTotal: "Batch total",
    chartIdle: `No download traffic in the last ${THROUGHPUT_SAMPLES} seconds`,
    chartRange: `Last ${THROUGHPUT_SAMPLES} seconds`,
    chartPeak: (speed) => `Peak ${speed}`,
  },

  lanes: {
    title: "Parallel slots",
    subtitle: `Up to ${MAX_PARALLEL_TASKS} tasks run at a time`,
    idle: "Idle",
    queued: (count) => (count === 1 ? "1 more queued, starting when a slot frees up" : `${count} more queued, starting in order as slots free up`),
    none: "No queued tasks",
    usage: (busy, queued) => `${busy}/${MAX_PARALLEL_TASKS} slots in use${queued > 0 ? `, ${queued} queued` : ""}`,
    progressLabel: (title) => `Progress: ${title}`,
    pausedProgressLabel: (title) => `Progress: ${title}, paused`,
  },

  filter: {
    ariaLabel: "Filter by status",
    all: "All",
    active: "In progress",
    done: "Completed",
    failed: "Failed or canceled",
  },

  group: {
    active: (count) => `In progress · ${count}`,
    finished: (count) => `Finished · ${count}`,
  },

  row: {
    listLabel: "Download tasks",
    tileLabel: (kind, status) => `${kind}, ${status}`,
    cancel: "Cancel task",
    pause: "Pause task",
    resume: "Resume task",
    retry: "Retry",
    viewBlocked: "View these files",
    viewInstance: "View instance",
    failedTag: "Failed",
    progressLabel: (title) => `Progress: ${title}`,
    stageLabel: (title) => `Current step progress: ${title}`,
    sizePending: "Size not known yet",
    waitingData: "Waiting for data",
    transfer: (done, total) => `${done} / ${total}`,
    transferPending: (done) => `${done} · total size not known yet`,
    speedEta: (speed, eta) => `${speed} · ${eta}`,
    doneWithAmount: (amount, took) => `${amount} · took ${took}`,
    doneNoSize: (took) => `Took ${took}`,
    doneReady: "Files already in place",
    failed: (reason) => `Failed: ${reason}`,
    cancelledAt: (pct) => `Canceled at ${pct}`,
  },

  eta: {
    soon: "almost done",
    seconds: (n) => `about ${n} sec`,
    minutes: (n) => `about ${n} min`,
    overHour: "over 1 hr",
  },

  took: {
    seconds: (n) => `${n} sec`,
  },

  empty: {
    title: "The download queue is empty",
    body: `When you create an instance, import a modpack, or install a mod, the task is queued here. Up to ${MAX_PARALLEL_TASKS} tasks run at a time.`,
    discover: "Go to Discover",
    create: "New instance",
  },

  filterEmpty: {
    active: { title: "No tasks in progress" },
    done: { title: "No completed tasks", body: "Completed tasks may have been cleared." },
    failed: { title: "No failed or canceled tasks" },
  },

  loadError: {
    retry: "Retry",
  },

  offline: {
    title: "No network connection",
    body: "Downloads in progress keep retrying, and are marked as failed if there's still no connection when the retries run out. You can retry them once you're back online.",
    retryReason: "Connect to the internet to retry",
  },
} satisfies Copy<typeof zh.TASKS_COPY>;
