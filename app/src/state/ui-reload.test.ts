// 换语言要重新加载界面：有任务进行中、游戏在加载或运行时挡住，结束了就放行。
import { describe, expect, it } from "vitest";
import type { Task } from "../domain/types";
import { sessionExited, sessionLaunched, startSession, type SessionState } from "./session";
import { newTask } from "./tasks";
import { uiReloadBlocker } from "./ui-reload";

const T0 = 1_720_000_000_000;

const task: Task = newTask({ id: "t1", kind: "java", title: "Java 21", detail: "", instanceId: null, gameDir: null, spec: { command: "install_java", args: { requiredMajor: 21 } } }, T0);
const loading: SessionState = startSession("生存", "launch-1", { uuid: "u-1", name: "Steve", kind: "offline" }, T0, null);
const running = sessionLaunched(loading, "launch-1", T0 + 1000);
const stopped = sessionExited(running, { versionId: "生存", crashed: false, killed: false }, T0 + 2000);
const crashed = sessionExited(running, { versionId: "生存", crashed: true, killed: false }, T0 + 2000);

describe("重新加载界面的阻挡原因", () => {
  it("什么都没在跑时可以重新加载", () => {
    expect(uiReloadBlocker({ tasks: [], sessions: [] })).toBeNull();
  });

  it("任务排队或运行中挡住，完成、失败、取消之后放行", () => {
    for (const status of ["queued", "running"] as const) expect(uiReloadBlocker({ tasks: [{ ...task, status }], sessions: [] })).toBe("tasks");
    for (const status of ["done", "failed", "cancelled"] as const) expect(uiReloadBlocker({ tasks: [{ ...task, status }], sessions: [] })).toBeNull();
  });

  it("任一局游戏在加载或运行时挡住，退出与崩溃之后放行", () => {
    expect(uiReloadBlocker({ tasks: [], sessions: [loading] })).toBe("game");
    expect(uiReloadBlocker({ tasks: [], sessions: [stopped, running] })).toBe("game");
    expect(uiReloadBlocker({ tasks: [], sessions: [stopped, crashed] })).toBeNull();
  });

  it("任务与游戏都在时报任务", () => {
    expect(uiReloadBlocker({ tasks: [{ ...task, status: "running" }], sessions: [running] })).toBe("tasks");
  });
});
