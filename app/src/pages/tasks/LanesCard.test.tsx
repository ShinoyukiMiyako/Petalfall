// @vitest-environment jsdom
// 并行通道卡里换下的那份任务：退场中按任务 id 读实时任务，淡出途中任务被「清除已结束」拿掉时沿用上一次读到的，不退回 props。
// 整页里通道卡随每次进度重画，换下的那份冻结的是完成前最后一次上报，标识与完成后的相同：退回它也照样停在满格（同一标识
// 只增不减），整页用例分不出两种写法。这里由用例直接给通道卡上一批的任务，冻结的那份与完成后的标识不同，退回它就跳回上一批的进度。
// 帧跟着假时钟走，不推进就不播退场：清除之后换下的那份仍在原处。
import { MotionConfig } from "framer-motion";
import { act } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { TASK_STATUS_LABEL } from "../../copy/flows";
import type { Task } from "../../domain/types";
import { CORE_EVENT } from "../../ipc/tasks";
import { LauncherProvider } from "../../state/launcher";
import type { LauncherStore } from "../../state/store";
import { progressTrack } from "../../state/tasks";
import { render, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, deferred, emit, resetRecorder, settle, startedStore, type Deferred } from "../../test/launcher";
import { TASKS_COPY } from "./copy";
import { LanesCard } from "./LanesCard";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const MB = 1024 * 1024;
const JAVA_8 = { component: "java-runtime-delta", version: { major: 8, minor: 0, security: 1, patch: 0, build: 1, raw: "1.8.0_1" }, java_executable: "C:/java8.exe" };

let view: Rendered | undefined;
let store: LauncherStore;
let runs: Deferred<unknown>[];

beforeEach(async () => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  bootOverrides(ipc);
  runs = [];
  ipc.overrides.set("install_java", () => {
    const run = deferred<unknown>();
    runs.push(run);
    return run.promise;
  });
  store = await startedStore();
});

const flush = () =>
  act(async () => {
    await settle();
  });

/** 减少动画：没有收尾这一拍，任务完成的那一刻就让出通道，换下的那份只淡出。 */
function lanes(running: readonly Task[]) {
  return (
    <MotionConfig reducedMotion="always">
      <LauncherProvider store={store}>
        <LanesCard running={running} finishing={[]} queued={[]} />
      </LauncherProvider>
    </MotionConfig>
  );
}

function taskOf(id: string): Task {
  const task = store.getState().tasks.find((t) => t.id === id);
  if (task === undefined) throw new Error(`任务 ${id} 不在任务表里`);
  return task;
}

it("换下的那份淡出途中任务被清除：沿用上一次读到的已完成任务画满格，不跳回冻结时那一批的进度", async () => {
  await act(() => store.actions.installJava(8));
  await flush();
  const [{ id }] = store.getState().tasks;
  const attempt = `${id}#1`;
  act(() => emit(CORE_EVENT, { kind: "download", task_id: attempt, total: 10, finished: 6, bytes: 60 * MB, total_bytes: 100 * MB, speed: 5 * MB }));
  const firstBatch = taskOf(id);
  view = render(lanes([firstBatch]));
  const bar = view.container.querySelector('[role="progressbar"]');
  if (bar === null) throw new Error("通道里没有进度条");
  expect(bar.getAttribute("aria-valuenow")).toBe("60");

  // 新一批到了、任务随即完成，通道卡在这之间没有再画：让出通道时冻结的那份停在上一批
  act(() => emit(CORE_EVENT, { kind: "download", task_id: attempt, total: 4, finished: 1, bytes: 10 * MB, total_bytes: 40 * MB, speed: 5 * MB }));
  runs[0].resolve(JAVA_8);
  await flush();
  const done = taskOf(id);
  expect(done.status).toBe("done");
  expect(progressTrack(done)).not.toBe(progressTrack(firstBatch));
  view.rerender(lanes([]));
  expect(bar.closest("[inert]")).not.toBeNull();
  expect(bar.getAttribute("aria-valuenow")).toBe("100");

  act(() => store.actions.clearFinishedTasks());
  await flush();
  expect(store.getState().tasks).toEqual([]);
  expect(bar.isConnected).toBe(true);
  expect(bar.getAttribute("aria-valuenow")).toBe("100");
});

it("同版本的几个新建实例：通道里、悬停提示与读屏名称都带上实例名", async () => {
  ipc.overrides.set("install_version", () => new Promise(() => undefined));
  for (const name of ["建筑创造", "和朋友联机"]) await act(() => store.actions.createInstance({ name, mcVersion: "1.21.1", loader: "vanilla", loaderVersion: null, cover: "grass" }));
  await flush();
  view = render(lanes(store.getState().tasks));
  const names = [...view.container.querySelectorAll("ol > li [title]")].map((el) => [el.textContent, el.getAttribute("title")]);
  expect(names).toEqual([
    ["建筑创造 · 安装 1.21.1", "建筑创造 · 安装 1.21.1"],
    ["和朋友联机 · 安装 1.21.1", "和朋友联机 · 安装 1.21.1"],
  ]);
  const labels = [...view.container.querySelectorAll('[role="progressbar"]')].map((el) => el.getAttribute("aria-label"));
  expect(labels).toEqual(["建筑创造 · 安装 1.21.1 的进度", "和朋友联机 · 安装 1.21.1 的进度"]);
});

it("暂停着的通道写出「已暂停」，读屏名称也带上状态；继续后两处一起撤掉", async () => {
  await act(() => store.actions.installJava(8));
  await flush();
  const [{ id, title }] = store.getState().tasks;
  await act(() => store.actions.pauseTask(id));
  view = render(lanes([taskOf(id)]));
  const bar = () => {
    const found = view?.container.querySelector('[role="progressbar"]');
    if (found === null || found === undefined) throw new Error("通道里没有进度条");
    return found;
  };
  expect(bar().getAttribute("aria-label")).toBe(TASKS_COPY.lanes.pausedProgressLabel(title));
  expect(view.container.textContent).toContain(TASK_STATUS_LABEL.paused);

  await act(() => store.actions.resumeTask(id));
  view.rerender(lanes([taskOf(id)]));
  expect(bar().getAttribute("aria-label")).toBe(TASKS_COPY.lanes.progressLabel(title));
  expect(view.container.textContent).not.toContain(TASK_STATUS_LABEL.paused);
});
