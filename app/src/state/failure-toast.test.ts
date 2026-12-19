// @vitest-environment jsdom
// 失败通知随任务离开失败而撤下：重试排回队列、清除已结束之后，通知说的失败已经不成立，上面的「重试」再点也会被拒。
// 合并的「n 个下载失败」等报的任务都离开失败才撤；被拒的重试任务仍是失败，通知留着。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { LauncherStore } from "./store";
import type { Toast } from "./toasts";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_720_000_000_000;
const A = "D:\\Games\\.minecraft";
const B = "E:\\HMCL\\.minecraft";
const BACKUP_FAILED = "备份「新的世界」失败";

let store: LauncherStore;
let instances: InstanceDto[];

async function switchTo(dir: string, list: InstanceDto[]): Promise<void> {
  ipc.overrides.set("set_game_directory", () => null);
  ipc.overrides.set("get_config", () => configDto({ game_dir: dir }));
  instances = list;
  await store.actions.setGameDirectory(dir);
  await settle();
  expect(store.getState().settings?.gameDir).toBe(dir);
}

/** 在当前目录里发起一次备份并让它失败，返回任务 id。 */
async function failedBackup(): Promise<string> {
  ipc.overrides.set("backup_world", () => {
    throw new IpcError("io", "磁盘满了");
  });
  await store.actions.backupWorld("生存", "新的世界", "新的世界");
  await settle();
  return lastTaskFailed();
}

/** 下载 Java major；install_java 由调用方先设好。返回任务 id。 */
async function javaTask(major: number): Promise<string> {
  await store.actions.installJava(major);
  await settle();
  const task = store.getState().tasks.find((t) => t.spec.command === "install_java" && t.spec.args.requiredMajor === major);
  if (task === undefined) throw new Error(`没有排进 Java ${major}`);
  return task.id;
}

function lastTaskFailed(): string {
  const task = store.getState().tasks.at(-1);
  if (task === undefined) throw new Error("没有排进任务");
  expect(task.status).toBe("failed");
  return task.id;
}

/** install_java：fail 里的版本以「原因」失败，其余一直不返回（重试后停在运行中）。 */
function javaFails(fail: Record<number, string>): void {
  ipc.overrides.set("install_java", (args) => {
    const reason = fail[args.requiredMajor as number];
    return reason === undefined ? new Promise(() => undefined) : Promise.reject(new IpcError("io", reason));
  });
}

function toastOf(title: string): Toast {
  const toast = store.getState().toasts.find((t) => t.title === title);
  if (toast === undefined) throw new Error(`没有标题为「${title}」的通知`);
  return toast;
}

function errorTitles(): string[] {
  return store
    .getState()
    .toasts.filter((t) => t.tone === "error")
    .map((t) => t.title);
}

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  resetRecorder(ipc);
  instances = [instanceDto("生存")];
  bootOverrides(ipc, { instances, config: configDto({ game_dir: A }) });
  ipc.overrides.set("list_instances", () => instances);
  store = await startedStore();
});

afterEach(() => {
  store.stop();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("单条失败通知", () => {
  it("重试排回队列即撤下；这一次又失败时另起一条，不与已撤的那条合并成「2 个下载失败」", async () => {
    javaFails({ 21: "连接超时" });
    const id = await javaTask(21);
    const first = toastOf("下载失败：下载 Java 21");
    expect([first.body, first.action?.label]).toEqual(["连接超时", "重试"]);

    store.actions.retryTask(id);
    expect(store.getState().toasts.some((t) => t.id === first.id)).toBe(false);

    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "failed", attempt: 2 });
    const again = toastOf("下载失败：下载 Java 21");
    expect(again.id).not.toBe(first.id);
    expect(errorTitles()).toEqual(["下载失败：下载 Java 21"]);
  });

  it("重试被拒（游戏目录已切换）：任务仍是失败，通知留着；之后任务表再变化也不撤", async () => {
    const id = await failedBackup();
    const toast = toastOf(BACKUP_FAILED);
    await switchTo(B, [instanceDto("生存")]);
    expect(() => store.actions.retryTask(id)).toThrow(`此任务发起于游戏目录 ${A}`);

    javaFails({});
    await javaTask(21);
    expect(store.getState().tasks.find((t) => t.id === id)?.status).toBe("failed");
    expect(store.getState().toasts.some((t) => t.id === toast.id)).toBe(true);
  });
});

describe("合并的「n 个下载失败」", () => {
  it("重试其一通知还在，两个都重试后撤下；合并窗口内再有失败另起一条单条通知，不带已重试的原因", async () => {
    javaFails({ 21: "连接超时", 17: "证书无效" });
    const j21 = await javaTask(21);
    const j17 = await javaTask(17);
    const merged = toastOf("2 个下载失败");
    expect(merged.body).toBe("原因各不相同");

    javaFails({});
    store.actions.retryTask(j21);
    await settle();
    expect(store.getState().toasts.some((t) => t.id === merged.id)).toBe(true);
    store.actions.retryTask(j17);
    await settle();
    expect(store.getState().toasts.some((t) => t.id === merged.id)).toBe(false);

    javaFails({ 25: "磁盘满了" });
    await javaTask(25);
    expect(Date.now() - T0).toBeLessThan(10_000);
    const single = toastOf("下载失败：下载 Java 25");
    expect(single.body).toBe("磁盘满了");
    expect(errorTitles()).toEqual(["下载失败：下载 Java 25"]);
  });
});

describe("清除与手动关闭", () => {
  it("「清除已结束」把失败的任务清掉后撤下通知", async () => {
    await failedBackup();
    const toast = toastOf(BACKUP_FAILED);
    store.actions.clearFinishedTasks();
    expect(store.getState().tasks).toEqual([]);
    expect(store.getState().toasts.some((t) => t.id === toast.id)).toBe(false);
  });

  it("先手动关掉通知再重试：照常排回、不报错，也不再出别的错误通知", async () => {
    const id = await failedBackup();
    store.actions.dismissToast(toastOf(BACKUP_FAILED).id);
    ipc.overrides.set("backup_world", () => new Promise(() => undefined));
    expect(() => store.actions.retryTask(id)).not.toThrow();
    await settle();
    expect(store.getState().tasks.find((t) => t.id === id)).toMatchObject({ status: "running", attempt: 2 });
    expect(callsOf(ipc, "backup_world")).toHaveLength(2);
    expect(errorTitles()).toEqual([]);
  });
});
