// @vitest-environment jsdom
// @module-tag heavy-page
// 更新面板换阶段时不塌、不硬切：开始安装时正文与底栏都留着，只换状态块与按钮状态；版本不在了时弹窗播完退场再走。
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { ACTION_ERROR } from "../copy/flows";
import { sourceSwitchedCopy, UPDATE_COPY } from "../copy/updater";
import { formatBytes } from "../domain/format";
import { IpcError } from "../ipc/errors";
import type { SwitchJudgmentDto, UpdateDto, UpdaterInfoDto } from "../ipc/system";
import { CORE_EVENT } from "../ipc/tasks";
import { COMPLETION_HOLD_S, SPEED_REFRESH_MS } from "../lib/progress-display";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../state/launcher";
import type { DownloadSource, UpdaterPhase } from "../state/updater/machine";
import { useUpdater, type UpdaterApi } from "../state/updater/useUpdater";
import { render, stepFrames, stubMatchMedia, stubResizeObserver } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { bootOverrides, callsOf, deferred, emit, resetRecorder, settle, type Deferred } from "../test/launcher";
import modalStyles from "../ui/Modal.module.css";
import { OverlayRoot } from "./overlay";
import { ShellProvider, useShell, type ShellApi } from "./shell";
import { UpdatePanelMount, updatePanelLayoutKey } from "./UpdatePanel";
import styles from "./UpdatePanel.module.css";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const UPDATE: UpdateDto = { version: "0.2.0", current_version: "0.1.0", notes: "修复若干问题", date: null, channel: "stable", switch: false };

let shell: ShellApi;
let launcher: LauncherApi;
let info: UpdaterInfoDto;
let install: Deferred<null>;

function Probe() {
  shell = useShell();
  launcher = useLauncher();
  return null;
}

let updater: UpdaterApi;

/** 切换目标只经「切换到…」进来：用例经它调 prepareSwitch。单独一个探针，整份订阅更新状态的重渲染不连带 Probe。 */
function UpdaterProbe() {
  updater = useUpdater();
  return null;
}

/** 报错通知的标题与正文，按弹出先后。 */
const errorToasts = () => launcher.state.toasts.filter((t) => t.tone === "error").map((t) => [t.title, t.body]);

const flush = () =>
  act(async () => {
    await settle();
  });

async function mountPanel(reduceMotion: boolean) {
  render(
    <AppearanceProvider initial={{ ...DEFAULT_APPEARANCE, petals: false, reduceMotion }}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
          <UpdaterProbe />
          <UpdatePanelMount />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

/** 已下好、等安装：打开面板。 */
async function openReady(reduceMotion = false) {
  await mountPanel(reduceMotion);
  act(() => shell.openUpdatePanel());
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("更新面板没有打开");
  return el;
}

/** 正文末尾随阶段替换的状态块。 */
const statusBlocks = () => [...dialog().querySelectorAll<HTMLElement>(`.${styles.status}`)];

/** 还能操作的按钮：换阶段时退场的那一组带 inert 留在原处淡出，不算。 */
function button(text: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === text && b.closest("[inert]") === null);
  if (found.length !== 1) throw new Error(`「${text}」按钮应当恰好一个，实为 ${found.length}`);
  return found[0];
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  info = { current_version: "0.1.0", supported: true, unsupported_reason: null, package_channel: "stable", preference: "stable", relation: "same", available: UPDATE, channel_heads: [], refused: [], downloaded_version: UPDATE.version, downloaded_channel: "stable", downloaded_intent: "update", install_on_exit: false, switch: null };
  install = deferred<null>();
  bootOverrides(ipc);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("updater_info", () => info);
  ipc.overrides.set("install_update", () => install.promise);
});

describe("开始安装", () => {
  it("正文不换成转圈：更新说明还在，状态块说明正在安装；底栏留着原来两个键，按下的转圈、另一个禁用", async () => {
    await openReady();
    // 打开时就在的状态块跟着弹窗一起出现，不单独淡入
    expect(statusBlocks().map((el) => [el.textContent, el.style.opacity])).toEqual([[UPDATE_COPY.readyNote, "1"]]);
    act(() => button(UPDATE_COPY.restartInstall).click());
    await flush();
    expect(dialog().textContent).toContain(UPDATE.notes);
    expect(dialog().textContent).toContain(UPDATE_COPY.installNote);
    // 已下好的说明那一块同帧移除、不留着退场，正在安装的一块从透明淡入
    const blocks = statusBlocks();
    expect(blocks.map((el) => el.textContent)).toEqual([UPDATE_COPY.installing]);
    expect(blocks[0].style.opacity).toBe("0");
    expect(dialog().textContent).not.toContain(UPDATE_COPY.readyNote);
    const restart = button(UPDATE_COPY.restartInstall);
    expect(restart.getAttribute("aria-busy")).toBe("true");
    expect(restart.getAttribute("aria-disabled")).toBe("true");
    expect(button(UPDATE_COPY.installOnExit).disabled).toBe(true);
    // 安装中不可关闭：没有右上角关闭键
    expect(dialog().querySelector('button[aria-label="关闭"]')).toBeNull();
  });

  it("从「退出时安装」改为现在安装：沿用那一面的底栏，「改为现在安装」转圈、「关闭」禁用", async () => {
    info = { ...info, install_on_exit: true };
    await openReady();
    act(() => button(UPDATE_COPY.switchToNow).click());
    await flush();
    expect(button(UPDATE_COPY.switchToNow).getAttribute("aria-busy")).toBe("true");
    expect(button(UPDATE_COPY.close).disabled).toBe(true);
  });

  it("安装没能拉起：回到已下载，两个键恢复可用，状态块换回已下好的说明", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await openReady();
    act(() => button(UPDATE_COPY.restartInstall).click());
    await flush();
    install.reject(new Error("安装程序没有启动"));
    await flush();
    expect(button(UPDATE_COPY.restartInstall).hasAttribute("aria-busy")).toBe(false);
    expect(button(UPDATE_COPY.installOnExit).disabled).toBe(false);
    expect(statusBlocks().map((el) => [el.textContent, el.style.opacity])).toEqual([[UPDATE_COPY.readyNote, "0"]]);
    expect(dialog().textContent).not.toContain(UPDATE_COPY.installing);
  });

  it("安装命令返回、这一版不在了：弹窗留在原处播退场，不随版本消失同帧卸载", async () => {
    await openReady();
    act(() => button(UPDATE_COPY.restartInstall).click());
    await flush();
    info = { ...info, available: null, downloaded_version: null };
    install.resolve(null);
    await flush();
    expect(shell.updatePanelOpen).toBe(false);
    expect(document.querySelector('[data-sk-modal-layer]:not([data-exiting])')).toBeNull();
    const leaving = document.querySelector<HTMLElement>("[data-sk-modal-layer][data-exiting]");
    expect(leaving?.textContent).toContain(UPDATE_COPY.panelTitle(UPDATE.version));
  });
});

describe("安装前写任务记录", () => {
  beforeEach(() => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
  });

  // 数据目录只读、盘满、文件被占用时任务记录写不进去，但更新包本身好好的：不能因此连更新都装不上
  it.each([
    { entry: UPDATE_COPY.restartInstall, installOnExit: false },
    { entry: UPDATE_COPY.switchToNow, installOnExit: true },
  ])("任务记录写不进去时按 $entry：只报任务记录没保存，照常安装，不报没能安装更新", async ({ entry, installOnExit }) => {
    const reason = `拒绝访问 tasks.json（${Math.floor(Math.random() * 1_000_000)}）`;
    ipc.overrides.set("save_task_journal", () => {
      throw new IpcError("io", reason);
    });
    info = { ...info, install_on_exit: installOnExit };
    await openReady();
    act(() => button(entry).click());
    await flush();
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(callsOf(ipc, "install_update")).toHaveLength(1);
    expect(button(entry).getAttribute("aria-busy")).toBe("true");
    expect(errorToasts()).toEqual([[ACTION_ERROR.saveJournal, reason]]);

    install.reject(new IpcError("install_failed", "安装程序没有启动"));
    await flush();
    expect(errorToasts()).toEqual([
      [ACTION_ERROR.saveJournal, reason],
      [UPDATE_COPY.installFailed, "安装程序没有启动"],
    ]);
  });

  it("任务记录写好了、安装没能拉起：只报没能安装更新", async () => {
    const reason = `安装程序没有启动（${Math.floor(Math.random() * 1_000_000)}）`;
    await openReady();
    act(() => button(UPDATE_COPY.restartInstall).click());
    await flush();
    expect(callsOf(ipc, "save_task_journal")).toHaveLength(1);
    expect(callsOf(ipc, "install_update")).toHaveLength(1);
    expect(errorToasts()).toEqual([]);

    install.reject(new IpcError("install_failed", reason));
    await flush();
    expect(errorToasts()).toEqual([[UPDATE_COPY.installFailed, reason]]);
  });
});

describe("下载进度的文字", () => {
  const TOTAL = 10 * 1024 * 1024;

  /** 点「下载」并拿到下载任务的 id：下载命令挂到 pending 落定为止，进度只由测试发的事件推动。 */
  async function startDownload(pending: Deferred<UpdateDto> = deferred<UpdateDto>()): Promise<string> {
    info = { ...info, downloaded_version: null };
    ipc.overrides.set("download_update", () => pending.promise);
    await openReady();
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    const taskId = callsOf(ipc, "download_update")[0].taskId;
    if (typeof taskId !== "string") throw new Error("下载命令没有带 taskId");
    return taskId;
  }

  const progress = (taskId: string, bytes: number) =>
    act(() => emit(CORE_EVENT, { kind: "download", task_id: taskId, total: 1, finished: 0, bytes, total_bytes: TOTAL, speed: 0 }));
  const sizeText = () => dialog().querySelector(`.${styles.progressText}`)?.textContent;
  const barValue = () => dialog().querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow");

  it("进度条随每条进度事件走；已下大小从 0 开始传的第一条立即换上，不停在 0 B，之后的字每 500 ms 才换一次", async () => {
    const taskId = await startDownload();
    progress(taskId, 0);
    await flush();
    expect(sizeText()).toBe(UPDATE_COPY.progress(formatBytes(0), formatBytes(TOTAL)));
    const step = SPEED_REFRESH_MS / 5;
    await act(() => vi.advanceTimersByTimeAsync(step));
    progress(taskId, TOTAL / 10);
    await flush();
    expect(barValue()).toBe("10");
    expect(sizeText()).toBe(UPDATE_COPY.progress(formatBytes(TOTAL / 10), formatBytes(TOTAL)));
    for (let i = 2; i <= 5; i++) {
      await act(() => vi.advanceTimersByTimeAsync(step));
      progress(taskId, (TOTAL * i) / 10);
      await flush();
      expect(barValue()).toBe(String(i * 10));
      expect(sizeText()).toBe(UPDATE_COPY.progress(formatBytes(TOTAL / 10), formatBytes(TOTAL)));
    }
    // 换上第一条之后间隔满的那一刻换上最近报上来的那一条
    await act(() => vi.advanceTimersByTimeAsync(step));
    expect(sizeText()).toBe(UPDATE_COPY.progress(formatBytes((TOTAL * 5) / 10), formatBytes(TOTAL)));
  });

  it("换源后进度从 0 重来：字立即回到 0，不停在作废的旧值上", async () => {
    const taskId = await startDownload();
    progress(taskId, TOTAL / 2);
    await act(() => vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS));
    expect(sizeText()).toBe(UPDATE_COPY.progress(formatBytes(TOTAL / 2), formatBytes(TOTAL)));
    await act(() => vi.advanceTimersByTimeAsync(100));
    act(() => emit(CORE_EVENT, { kind: "source", task_id: taskId, index: 1, count: 3, name: "hk" }));
    await flush();
    // 换源时总量也回到未知，只写已下大小
    expect(sizeText()).toBe(formatBytes(0));
  });

  it("换源与新源的第一条进度落在同一次渲染里：进度条直接跳到新值，不沿弹簧从上一个源的位置倒退着滑回去", async () => {
    const taskId = await startDownload();
    progress(taskId, (TOTAL * 8) / 10);
    await flush();
    const fill = () => {
      const el = dialog().querySelector<HTMLElement>('[role="progressbar"] > span');
      if (el === null) throw new Error("下载进度条没有填充层");
      return el;
    };
    /** 填充层此刻的 translateX 百分数：(进度 − 1) × 100。 */
    const offset = () => {
      const match = /^translateX\((-?[\d.]+)%\)$/.exec(fill().style.transform);
      if (match === null) throw new Error(`填充层的位移读不出：${fill().style.transform}`);
      return Number(match[1]);
    };
    const before = fill();
    expect(offset()).toBeCloseTo(-20, 6);
    // 两条事件同一次 act：中间那个总量未知的不定进度不提交，定进度的条不重挂
    act(() => {
      emit(CORE_EVENT, { kind: "source", task_id: taskId, index: 1, count: 3, name: "hk" });
      emit(CORE_EVENT, { kind: "download", task_id: taskId, total: 1, finished: 0, bytes: TOTAL / 10, total_bytes: TOTAL, speed: 0 });
    });
    expect(fill()).toBe(before);
    expect(barValue()).toBe("10");
    await stepFrames(1);
    expect(offset()).toBeCloseTo(-90, 6);
  });

  it("下载完成：进度块先留一拍，进度条推满、已下大小换到总量，「取消下载」不可用；收尾时长过了才换成已下好", async () => {
    const pending = deferred<UpdateDto>();
    const taskId = await startDownload(pending);
    // 最后一条进度停在五成到九成之间的任意一处，紧接着就报完成
    const last = Math.round(TOTAL * (0.5 + Math.random() * 0.4));
    progress(taskId, last);
    await flush();
    act(() => pending.resolve(UPDATE));
    await flush();
    expect(statusBlocks().map((el) => el.textContent)).toEqual([UPDATE_COPY.progress(formatBytes(TOTAL), formatBytes(TOTAL))]);
    expect(barValue()).toBe("100");
    const cancel = button(UPDATE_COPY.cancelDownload);
    expect(cancel.getAttribute("aria-disabled")).toBe("true");
    // 实际阶段已是已下好：按下去不发取消命令，也不报阶段不对
    act(() => cancel.click());
    await flush();
    expect([callsOf(ipc, "cancel_task"), errorToasts()]).toEqual([[], []]);
    await act(() => vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000 - 50));
    expect(dialog().textContent).not.toContain(UPDATE_COPY.readyNote);
    await act(() => vi.advanceTimersByTimeAsync(50));
    await flush();
    expect(statusBlocks().map((el) => el.textContent)).toEqual([UPDATE_COPY.readyNote]);
    expect(button(UPDATE_COPY.restartInstall).getAttribute("aria-disabled")).toBe(null);
  });
});

describe("弹窗形变的依赖", () => {
  const update = { version: "0.2.0", current_version: "0.1.0", notes: null, date: null, channel: "stable" as const, switch: false };
  const downloading = (bytes: number, source: DownloadSource | null): UpdaterPhase => ({ kind: "downloading", update, taskId: "t", bytes, totalBytes: 1200, source });
  const failed = (signature: boolean): UpdaterPhase => ({ kind: "download_failed", update, reason: "连接被重置", signature, network: null, sourcesTried: 1, refusal: null });
  const refused = (reason: string): UpdaterPhase => ({ kind: "download_failed", update, reason, signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" });
  const key = (phase: UpdaterPhase, gameRunning: boolean, channelNote: string | null = null) => updatePanelLayoutKey(phase, gameRunning, channelNote);

  it("下载进度与仍在第一个源时不变；换过源之后再换也不变（同样多一行提示）", () => {
    expect(key(downloading(0, null), false)).toBe(key(downloading(900, { index: 0, count: 3, name: "cn" }), false));
    expect(key(downloading(0, { index: 1, count: 3, name: "hk" }), false)).toBe(key(downloading(700, { index: 2, count: 3, name: "global" }), false));
  });

  it("换了源、换了阶段、游戏开始或结束、失败带不带后端原文、换了一版都变", () => {
    expect(key(downloading(0, { index: 1, count: 3, name: "hk" }), false)).not.toBe(key(downloading(0, null), false));
    expect(key({ kind: "ready", update }, true)).not.toBe(key({ kind: "ready", update }, false));
    expect(key({ kind: "ready", update }, false)).not.toBe(key({ kind: "install_on_exit", update }, false));
    // 签名不符时只有说明、没有原文，比别的失败少一段
    expect(key(failed(true), false)).not.toBe(key(failed(false), false));
    expect(key({ kind: "available", update }, false)).not.toBe(key({ kind: "available", update: { ...update, version: "0.3.0" } }, false));
  });

  it("通道说明行有没有、说的是哪一句都变", () => {
    const switches = "此版本属于测试版，安装后将切换到测试版。";
    const keeps = "此版本属于正式版，安装后仍接收测试版的更新。";
    const available: UpdaterPhase = { kind: "available", update };
    expect(key(available, false, switches)).not.toBe(key(available, false, null));
    expect(key(available, false, keeps)).not.toBe(key(available, false, null));
    expect(key(available, false, switches)).not.toBe(key(available, false, keeps));
    expect(key(available, false, switches)).toBe(key(available, false, switches));
  });

  it("被拒装与别的下载失败不同；被拒时后端原文不上面板，原文不同也不变", () => {
    expect(key(refused("包读不了这里的数据"), false)).not.toBe(key(failed(false), false));
    expect(key(refused("包读不了这里的数据"), false)).not.toBe(key(failed(true), false));
    expect(key(refused("包读不了这里的数据"), false)).toBe(key(refused("另一段后端原文"), false));
  });

  it("同一版、同一阶段，是不是切换目标也变：切换版多一段后果说明", () => {
    const target = { ...update, switch: true };
    for (const kind of ["available", "ready", "installing"] as const) {
      expect(key({ kind, update: target }, false)).not.toBe(key({ kind, update }, false));
      expect(key({ kind, update: target }, false)).toBe(key({ kind, update: { ...target } }, false));
    }
    expect(key(downloading(0, null), false)).not.toBe(key({ kind: "downloading", update: target, taskId: "t", bytes: 0, totalBytes: 1200, source: null }, false));
  });
});

describe("通道说明行", () => {
  /** 正文从上到下的几块：更新说明、通道说明行（有时）、安装说明；available 阶段没有状态块。 */
  const bodyBlocks = () => {
    const body = dialog().querySelector(`.${styles.panelBody}`);
    if (body === null) throw new Error("面板没有正文");
    return [...body.children].map((el) => el.textContent);
  };

  it.each([
    {
      name: "新版本属于包的通道：没有这一行",
      packageChannel: "stable",
      preference: "stable",
      update: UPDATE,
      line: null,
    },
    {
      name: "属于偏好的通道、不属于包的通道：装上以后就换过去",
      packageChannel: "stable",
      preference: "beta",
      update: { version: "0.3.0-beta.1", current_version: "0.1.0", notes: "修复若干问题", date: null, channel: "beta", switch: false },
      line: "此版本属于测试版，安装后将切换到测试版。",
    },
    {
      name: "偏好更快、收到了更慢的线上更新的版本：装上以后照常按偏好收更新",
      packageChannel: "dev",
      preference: "beta",
      update: { version: "1.0.0", current_version: "1.0.0-dev.60", notes: "修复若干问题", date: null, channel: "stable", switch: false },
      line: "此版本属于正式版，安装后仍接收测试版的更新。",
    },
  ] as const)("$name", async ({ packageChannel, preference, update, line }) => {
    const relation = packageChannel === preference ? "same" : packageChannel === "dev" ? "waiting" : "following";
    info = { ...info, current_version: update.current_version, package_channel: packageChannel, preference, relation, available: update, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    await openReady();
    const notes = `${UPDATE_COPY.notesTitle}${update.notes}`;
    expect(bodyBlocks()).toEqual(line === null ? [notes, UPDATE_COPY.installNote] : [notes, line, UPDATE_COPY.installNote]);
  });

  it.each([
    { name: "读不了这台电脑上的数据", code: "update_data_too_new", status: UPDATE_COPY.switchRefusal.data_too_new },
    { name: "签名不符", code: "update_signature_invalid", status: UPDATE_COPY.downloadFailedBecause(UPDATE_COPY.signatureInvalid) },
  ])("下好的包被丢弃（$name）：通道说明在原来那一行换成没有装上的说法，正文不多出一行", async ({ code, status }) => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const update: UpdateDto = { version: "0.3.0-beta.1", current_version: "0.1.0", notes: "修复若干问题", date: null, channel: "beta", switch: false };
    info = { ...info, preference: "beta", relation: "following", available: update, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => {
      throw new IpcError(code, "后端原文");
    });
    await openReady();
    const notes = `${UPDATE_COPY.notesTitle}${update.notes}`;
    expect(bodyBlocks()).toEqual([notes, "此版本属于测试版，安装后将切换到测试版。", UPDATE_COPY.installNote]);

    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(bodyBlocks()).toEqual([notes, "此版本属于测试版，未安装，尚未切换到测试版。", UPDATE_COPY.installNote, status]);
  });

  it("别的下载失败还能重试装上：通道说明照旧", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const update: UpdateDto = { version: "0.3.0-beta.1", current_version: "0.1.0", notes: "修复若干问题", date: null, channel: "beta", switch: false };
    info = { ...info, preference: "beta", relation: "following", available: update, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_download_failed", "连接被重置");
    });
    await openReady();
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(bodyBlocks().slice(0, 3)).toEqual([`${UPDATE_COPY.notesTitle}${update.notes}`, "此版本属于测试版，安装后将切换到测试版。", UPDATE_COPY.installNote]);
  });
});

describe("下好之后被拒装", () => {
  const footerButtons = () => [...dialog().querySelectorAll<HTMLButtonElement>(`.${modalStyles.footer} button`)].filter((b) => b.closest("[inert]") === null).map((b) => b.textContent);

  it("说明块是红色的「读不了这台电脑上的数据」，不写下载失败、不放后端原文；底栏只有「关闭」，没有重试", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    info = { ...info, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_data_too_new", "0.2.0 认得的数据格式比这台电脑上的旧");
    });
    await openReady();
    expect(footerButtons()).toEqual([UPDATE_COPY.skip, UPDATE_COPY.later, UPDATE_COPY.download]);
    act(() => button(UPDATE_COPY.download).click());
    await flush();

    const blocks = statusBlocks();
    expect(blocks.map((el) => el.textContent)).toEqual(["此版本无法读取本机数据，已丢弃，不会安装。"]);
    const callout = blocks[0].querySelector("[data-tone]");
    expect([callout?.getAttribute("data-tone"), callout?.getAttribute("role")]).toEqual(["danger", "alert"]);
    expect(dialog().textContent).not.toContain(UPDATE_COPY.downloadFailed);
    expect(dialog().textContent).not.toContain("认得的数据格式");
    expect(footerButtons()).toEqual([UPDATE_COPY.close]);

    act(() => button(UPDATE_COPY.close).click());
    await flush();
    expect(shell.updatePanelOpen).toBe(false);
    expect(callsOf(ipc, "download_update")).toHaveLength(1);
  });
});

describe("换阶段时弹窗形变", () => {
  const TOTAL = 1200;

  /** 面板被量布局的次数：Modal 只在 layoutKey 变了的那次重渲染量面板、播形变，不变时一次都不量。 */
  function countMeasures(el: HTMLElement): { count: number } {
    const counter = { count: 0 };
    const real = el.getBoundingClientRect.bind(el);
    el.getBoundingClientRect = () => {
      counter.count += 1;
      return real();
    };
    return counter;
  }

  it("下载进度回调不量面板；开始下载、换了下载源、下载失败这几次改变高度时才量", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    info = { ...info, downloaded_version: null };
    const pending = deferred<UpdateDto>();
    ipc.overrides.set("download_update", () => pending.promise);
    await openReady();
    const measures = countMeasures(dialog());

    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(measures.count).toBeGreaterThan(0);
    const taskId = callsOf(ipc, "download_update")[0].taskId;
    if (typeof taskId !== "string") throw new Error("下载命令没有带 taskId");

    measures.count = 0;
    for (const bytes of [0, 400, 800]) {
      act(() => emit(CORE_EVENT, { kind: "download", task_id: taskId, total: 1, finished: 0, bytes, total_bytes: TOTAL, speed: 0 }));
      await flush();
    }
    // 已下大小的字按节拍补上最后一条：这次重渲染同样不量面板
    await act(() => vi.advanceTimersByTimeAsync(SPEED_REFRESH_MS));
    expect(dialog().textContent).toContain(UPDATE_COPY.progress(formatBytes(800), formatBytes(TOTAL)));
    expect(measures.count).toBe(0);

    act(() => emit(CORE_EVENT, { kind: "source", task_id: taskId, index: 1, count: 3, name: "hk" }));
    await flush();
    const switched = sourceSwitchedCopy({ index: 1, count: 3 });
    if (switched === null) throw new Error("换到第二个源应当有提示");
    expect(dialog().textContent).toContain(switched);
    expect(measures.count).toBeGreaterThan(0);

    measures.count = 0;
    pending.reject(new Error("连接被重置"));
    await flush();
    expect(statusBlocks().map((el) => el.textContent)).toEqual([expect.stringContaining("连接被重置")]);
    expect(measures.count).toBeGreaterThan(0);
  });
});

describe("换阶段时底栏换组", () => {
  /** 底栏里的每个键与包着它、随阶段淡入淡出的那一层（键外面可能还有一层提示宿主）。 */
  const footerItems = () =>
    [...dialog().querySelectorAll<HTMLButtonElement>(`.${modalStyles.footer} button`)].map((b) => ({
      button: b,
      item: b.closest<HTMLElement>(`.${styles.footerItem}, .${styles.footerStart}`),
      leaving: b.closest("[inert]") !== null,
    }));

  async function openAvailable(reduceMotion = false) {
    info = { ...info, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => deferred<UpdateDto>().promise);
    await openReady(reduceMotion);
  }

  it("开始下载：原来三个键留在原处淡出、点不到，「后台下载」「取消下载」各包一层从透明淡入，不在同一帧整组换掉", async () => {
    await openAvailable();
    const before = footerItems();
    expect(before.map((f) => [f.button.textContent, f.item?.className, f.leaving])).toEqual([
      [UPDATE_COPY.skip, styles.footerStart, false],
      [UPDATE_COPY.later, styles.footerItem, false],
      [UPDATE_COPY.download, styles.footerItem, false],
    ]);
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    const after = footerItems();
    // 退场的还是原来那三个节点（不重挂成别的样子），叠在新键上面淡出时点不到、聚焦不到
    const leaving = after.filter((f) => f.leaving);
    expect([leaving.length, leaving.every((f, i) => f.button === before[i].button)]).toEqual([3, true]);
    expect(after.filter((f) => !f.leaving).map((f) => [f.button.textContent, f.item?.className, f.item?.style.opacity, f.item?.style.transform])).toEqual([
      [UPDATE_COPY.background, styles.footerItem, "0", "scale(0.98)"],
      [UPDATE_COPY.cancelDownload, styles.footerItem, "0", "scale(0.98)"],
    ]);
  });

  it("减少动画：新的一组只从透明淡入，不带缩放", async () => {
    await openAvailable(true);
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(footerItems().filter((f) => !f.leaving).map((f) => [f.button.textContent, f.item?.style.opacity, f.item?.style.transform])).toEqual([
      [UPDATE_COPY.background, "0", ""],
      [UPDATE_COPY.cancelDownload, "0", ""],
    ]);
  });

  it("开始安装：沿用的两个键还是原来那两个节点，不退场也不重播入场", async () => {
    await openReady();
    const before = footerItems();
    expect(before.map((f) => f.button.textContent)).toEqual([UPDATE_COPY.installOnExit, UPDATE_COPY.restartInstall]);
    act(() => button(UPDATE_COPY.restartInstall).click());
    await flush();
    const after = footerItems();
    expect(after.map((f, i) => [f.button === before[i].button, f.item === before[i].item, f.leaving, f.item?.style.opacity])).toEqual([
      [true, true, false, "1"],
      [true, true, false, "1"],
    ]);
  });

  /** 包着键的那一层此刻的不透明度：换组时它由 framer-motion 逐帧写在行内样式上。 */
  function opacityOf(f: ReturnType<typeof footerItems>[number]): number {
    const value = f.item?.style.opacity;
    if (value === undefined || value === "") throw new Error(`「${f.button.textContent}」外面那层没有行内不透明度`);
    return Number(value);
  }

  /**
   * 换组之后逐帧记下退场的一组（带 inert）里最实的一项、新的一组里最虚的一项的不透明度，退场项移除之后记 0。
   * 两组的键不同宽、不同左缘，两边都还实着的帧就是错位叠在一起的两行字。
   */
  async function trackSwap(frames: number): Promise<{ leaving: number; entering: number }[]> {
    const rows: { leaving: number; entering: number }[] = [];
    for (let i = 0; i < frames; i++) {
      await stepFrames(1);
      const items = footerItems();
      rows.push({ leaving: Math.max(0, ...items.filter((f) => f.leaving).map(opacityOf)), entering: Math.min(...items.filter((f) => !f.leaving).map(opacityOf)) });
    }
    return rows;
  }

  it.each(["开始下载", "下载完成"] as const)("%s：旧的一组先掉下去，两组都还过 0.3 的帧至多一帧；新的一组照常淡入，不往后推", async (moment) => {
    const TOTAL = 1200;
    const pending = deferred<UpdateDto>();
    info = { ...info, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => pending.promise);
    await openReady();
    // 弹窗的入场先播完，换组从静止的底栏开始
    await stepFrames(40);
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    let entering: string[] = [UPDATE_COPY.background, UPDATE_COPY.cancelDownload];
    if (moment === "下载完成") {
      await stepFrames(40);
      const taskId = callsOf(ipc, "download_update")[0].taskId;
      act(() => emit(CORE_EVENT, { kind: "download", task_id: taskId, total: 1, finished: 0, bytes: TOTAL / 2, total_bytes: TOTAL, speed: 0 }));
      await flush();
      act(() => pending.resolve(UPDATE));
      await flush();
      // 收尾一拍到点的那一刻换成已下好，此后一帧都还没走
      await act(() => vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000));
      await flush();
      entering = [UPDATE_COPY.installOnExit, UPDATE_COPY.restartInstall];
    }
    // 换组那次提交刚落下：旧组还全实着，新组停在透明处等第一帧画出来
    const swapped = footerItems();
    expect([swapped.filter((f) => !f.leaving).map((f) => [f.button.textContent, opacityOf(f)]), swapped.filter((f) => f.leaving).every((f) => opacityOf(f) === 1)]).toEqual([
      entering.map((text) => [text, 0]),
      true,
    ]);
    const rows = await trackSwap(12);
    const trace = JSON.stringify(rows);
    expect(rows.filter((r) => r.leaving > 0.3 && r.entering > 0.3).length, trace).toBeLessThanOrEqual(1);
    // 新组的淡入没有为了让旧组而往后挪：等画出第一帧就起步（至多两帧），起步后第 5 帧（约 80 ms）已过 0.95，那时旧组已经移除
    const start = rows.findIndex((r) => r.entering > 0);
    expect(start, trace).toBeGreaterThan(0);
    expect(start, trace).toBeLessThanOrEqual(2);
    expect(rows[start + 5].leaving, trace).toBe(0);
    expect(rows[start + 5].entering, trace).toBeGreaterThan(0.95);
  });
});

describe("换阶段时键盘焦点", () => {
  const TOTAL = 1200;

  /** 键盘按下底栏的一个键：焦点先落在它上面再按（jsdom 的 click() 不挪焦点）。 */
  function press(text: string) {
    const target = button(text);
    target.focus();
    act(() => target.click());
  }

  /** 有新版本、还没下：下载命令依次挂到这几个 pending 落定为止，重试时再发的那一次拿下一个。 */
  async function openAvailable(...pending: Deferred<UpdateDto>[]) {
    info = { ...info, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => {
      const next = pending.shift();
      if (next === undefined) throw new Error("下载命令发得比预期的多");
      return next.promise;
    });
    await openReady();
  }

  it("按「下载更新」：焦点交给新出现的「后台下载」，不留在淡出的旧键上", async () => {
    await openAvailable(deferred<UpdateDto>());
    press(UPDATE_COPY.download);
    await flush();
    expect(document.activeElement).toBe(button(UPDATE_COPY.background));
  });

  it("按「取消下载」退回可下载：焦点交给「下载更新」", async () => {
    const pending = deferred<UpdateDto>();
    ipc.overrides.set("cancel_task", () => true);
    await openAvailable(pending);
    press(UPDATE_COPY.download);
    await flush();
    press(UPDATE_COPY.cancelDownload);
    await flush();
    expect(callsOf(ipc, "cancel_task")).toHaveLength(1);
    // 后端取消了任务，下载命令以取消返回
    pending.reject(new IpcError("cancelled", "任务已取消"));
    await flush();
    expect(statusBlocks()).toEqual([]);
    expect(document.activeElement).toBe(button(UPDATE_COPY.download));
  });

  it("下载失败：焦点交给「重试」；按「重试」再交给「后台下载」", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const first = deferred<UpdateDto>();
    await openAvailable(first, deferred<UpdateDto>());
    press(UPDATE_COPY.download);
    await flush();
    first.reject(new Error("连接被重置"));
    await flush();
    expect(document.activeElement).toBe(button(UPDATE_COPY.retry));
    press(UPDATE_COPY.retry);
    await flush();
    expect(callsOf(ipc, "download_update")).toHaveLength(2);
    expect(document.activeElement).toBe(button(UPDATE_COPY.background));
  });

  it("下好之后被拒装：焦点交给只剩下的「关闭」", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    info = { ...info, downloaded_version: null, downloaded_channel: null, downloaded_intent: null };
    ipc.overrides.set("download_update", () => {
      throw new IpcError("update_data_too_new", "0.2.0 认得的数据格式比这台电脑上的旧");
    });
    await openReady();
    press(UPDATE_COPY.download);
    await flush();
    expect(document.activeElement).toBe(button(UPDATE_COPY.close));
  });

  it.each([UPDATE_COPY.background, UPDATE_COPY.cancelDownload])("下载完成时焦点停在「%s」上：收尾那一拍不动，换成已下好时交给「重启并安装」", async (resting) => {
    const pending = deferred<UpdateDto>();
    await openAvailable(pending);
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    const taskId = callsOf(ipc, "download_update")[0].taskId;
    act(() => emit(CORE_EVENT, { kind: "download", task_id: taskId, total: 1, finished: 0, bytes: TOTAL / 2, total_bytes: TOTAL, speed: 0 }));
    await flush();
    const before = button(resting);
    before.focus();
    act(() => pending.resolve(UPDATE));
    await flush();
    // 收尾那一拍还画着下载中的底栏：键没换，焦点不挪
    expect([document.activeElement === before, before.closest("[inert]")]).toEqual([true, null]);
    await act(() => vi.advanceTimersByTimeAsync(COMPLETION_HOLD_S * 1000));
    await flush();
    expect(statusBlocks().map((el) => el.textContent)).toEqual([UPDATE_COPY.readyNote]);
    expect(document.activeElement).toBe(button(UPDATE_COPY.restartInstall));
  });

  it("按「退出时安装」：焦点交给「关闭」，不落在「改为现在安装」上，连按回车不会当场装", async () => {
    ipc.overrides.set("set_install_on_exit", () => null);
    await openReady();
    press(UPDATE_COPY.installOnExit);
    await flush();
    expect(callsOf(ipc, "set_install_on_exit")).toEqual([{ enabled: true }]);
    expect(document.activeElement).toBe(button(UPDATE_COPY.close));
  });

  it("开始安装：焦点留在按下的「重启并安装」上（还是原来那个节点）", async () => {
    await openReady();
    const restart = button(UPDATE_COPY.restartInstall);
    press(UPDATE_COPY.restartInstall);
    await flush();
    expect([document.activeElement === restart, restart.getAttribute("aria-busy")]).toEqual([true, "true"]);
  });

  it("焦点不在底栏时换阶段不抢：停在弹窗本身就留在那里", async () => {
    await openAvailable(deferred<UpdateDto>());
    expect(document.activeElement).toBe(dialog());
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(button(UPDATE_COPY.background).closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(dialog());
  });

  it("焦点已经丢回 body 时换阶段：交给新一组的主键", async () => {
    await openAvailable(deferred<UpdateDto>());
    dialog().blur();
    expect(document.activeElement).toBe(document.body);
    act(() => button(UPDATE_COPY.download).click());
    await flush();
    expect(document.activeElement).toBe(button(UPDATE_COPY.background));
  });
});

describe("切换到更慢的通道", () => {
  const SWITCH: UpdateDto = { version: "1.0.0-beta.5", current_version: "1.0.0-dev.60", notes: "测试版的说明", date: null, channel: "beta", switch: true };
  const READY: SwitchJudgmentDto = { target_channel: "beta", state: "ready", version: SWITCH.version, date: null };

  /** 包是预览版、偏好测试版，等待中；测试版清单上的就是切换目标。 */
  const waiting = (overrides: Partial<UpdaterInfoDto> = {}): UpdaterInfoDto => ({
    current_version: SWITCH.current_version,
    supported: true,
    unsupported_reason: null,
    package_channel: "dev",
    preference: "beta",
    relation: "waiting",
    available: null,
    channel_heads: [{ channel: "beta", state: "published", version: SWITCH.version, date: null }],
    refused: [],
    downloaded_version: null,
    downloaded_channel: null,
    downloaded_intent: null,
    install_on_exit: false,
    switch: READY,
    ...overrides,
  });
  /** 已下载的切换包：后端只报版本、所属通道与用意。 */
  const downloaded = () => waiting({ downloaded_version: SWITCH.version, downloaded_channel: "beta", downloaded_intent: "switch" });

  const footerButtons = () => [...dialog().querySelectorAll<HTMLButtonElement>(`.${modalStyles.footer} button`)].filter((b) => b.closest("[inert]") === null).map((b) => b.textContent);
  const title = () => dialog().querySelector("h2")?.textContent;
  const bodyBlocks = () => {
    const body = dialog().querySelector(`.${styles.panelBody}`);
    if (body === null) throw new Error("面板没有正文");
    return [...body.children].map((el) => el.textContent);
  };

  /** 点「切换到…」、判定为 ready，打开面板。切换的下载命令依次按 downloads 的结果回。 */
  async function openSwitch(...downloads: (() => unknown)[]) {
    info = waiting();
    ipc.overrides.set("prepare_channel_switch", () => ({ judgment: READY, candidate: SWITCH }));
    ipc.overrides.set("download_channel_switch", () => {
      const next = downloads.shift();
      if (next === undefined) throw new Error("切换的下载命令发得比预期的多");
      return next();
    });
    await mountPanel(false);
    await act(() => updater.prepareSwitch());
    act(() => shell.openUpdatePanel());
    await flush();
  }

  it("标题写明切换到哪条线、副标题写当前的通道；说明块、后果说明与安装说明换成切换的说法，没有通道说明行", async () => {
    await openSwitch();
    expect(title()).toBe(UPDATE_COPY.switchPanelTitle("beta", SWITCH.version));
    expect(dialog().textContent).toContain(UPDATE_COPY.switchPanelSubtitle("dev", SWITCH.current_version, null));
    expect(bodyBlocks()).toEqual([`${UPDATE_COPY.switchNotesTitle}${SWITCH.notes}`, UPDATE_COPY.switchConsequence("dev", "beta"), UPDATE_COPY.switchInstallNote]);
    // 旧版本保存实例设置时会丢掉不认识的字段：不能许诺设置都留着
    expect(dialog().textContent).not.toContain("设置都留着");
  });

  it("可下载时底栏只有「稍后」「下载此版本」，没有「跳过此版本」；「稍后」关面板即放弃，不调后端", async () => {
    await openSwitch();
    expect(footerButtons()).toEqual([UPDATE_COPY.later, UPDATE_COPY.switchDownload]);
    act(() => button(UPDATE_COPY.later).click());
    await flush();
    expect([shell.updatePanelOpen, updater.state.phase.kind, callsOf(ipc, "cancel_channel_switch")]).toEqual([false, "idle", []]);
  });

  it("「下载此版本」只走切换的下载命令，带着面板上的版本；不碰普通下载", async () => {
    const pending = deferred<UpdateDto>();
    await openSwitch(() => pending.promise);
    act(() => button(UPDATE_COPY.switchDownload).click());
    await flush();
    expect(callsOf(ipc, "download_channel_switch")).toEqual([{ taskId: expect.any(String), expectedVersion: SWITCH.version }]);
    expect(callsOf(ipc, "download_update")).toEqual([]);
    expect(footerButtons()).toEqual([UPDATE_COPY.background, UPDATE_COPY.cancelDownload]);
    expect(dialog().querySelector('[role="progressbar"]')?.getAttribute("aria-label")).toBe(UPDATE_COPY.switchDownloading("beta", SWITCH.version));
  });

  it("能重试的失败：「重试」再走切换的下载命令，版本不变", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await openSwitch(
      () => {
        throw new IpcError("update_download_failed", "连接被重置");
      },
      () => deferred<UpdateDto>().promise,
    );
    act(() => button(UPDATE_COPY.switchDownload).click());
    await flush();
    expect(footerButtons()).toEqual([UPDATE_COPY.later, UPDATE_COPY.retry]);
    act(() => button(UPDATE_COPY.retry).click());
    await flush();
    expect(callsOf(ipc, "download_channel_switch").map((args) => args.expectedVersion)).toEqual([SWITCH.version, SWITCH.version]);
    expect(callsOf(ipc, "download_update")).toEqual([]);
  });

  it.each([
    { code: "update_data_too_new", note: UPDATE_COPY.switchRefusal.data_too_new },
    { code: "update_switch_target_unsupported", note: UPDATE_COPY.switchRefusal.target_unsupported("beta") },
    { code: "update_below_floor", note: UPDATE_COPY.switchRefusal.below_floor("beta") },
    { code: "update_not_available", note: UPDATE_COPY.switchRefusal.target_changed("beta") },
  ])("$code：红色说明块写明原因、不放后端原文，底栏只剩「关闭」；关掉即放弃，不调后端", async ({ code, note }) => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await openSwitch(() => {
      throw new IpcError(code, "后端原文");
    });
    act(() => button(UPDATE_COPY.switchDownload).click());
    await flush();
    const blocks = statusBlocks();
    expect(blocks.map((el) => el.textContent)).toEqual([note]);
    expect(blocks[0].querySelector("[data-tone]")?.getAttribute("data-tone")).toBe("danger");
    expect(dialog().textContent).not.toContain("后端原文");
    expect(footerButtons()).toEqual([UPDATE_COPY.close]);

    act(() => button(UPDATE_COPY.close).click());
    await flush();
    expect([shell.updatePanelOpen, updater.state.phase.kind, callsOf(ipc, "cancel_channel_switch")]).toEqual([false, "idle", []]);
    expect(callsOf(ipc, "download_channel_switch")).toHaveLength(1);
  });

  it("切换包已下载：状态块说此版本已下载，左下「取消切换」，右边「稍后」「重启并切换」，没有「退出时安装」", async () => {
    info = downloaded();
    await openReady();
    expect(title()).toBe(UPDATE_COPY.switchPanelTitle("beta", SWITCH.version));
    expect(statusBlocks().map((el) => el.textContent)).toEqual([UPDATE_COPY.switchReadyNote]);
    expect(footerButtons()).toEqual([UPDATE_COPY.cancelSwitch, UPDATE_COPY.later, UPDATE_COPY.restartSwitch]);
    expect(button(UPDATE_COPY.cancelSwitch).closest(`.${styles.footerStart}`)).not.toBeNull();
    expect(dialog().textContent).not.toContain(UPDATE_COPY.installOnExit);
  });

  it("普通更新已下载：没有「取消切换」，仍是「退出时安装」「重启并安装」", async () => {
    await openReady();
    expect(footerButtons()).toEqual([UPDATE_COPY.installOnExit, UPDATE_COPY.restartInstall]);
  });

  it("「稍后」只关面板，不调取消切换，切换包留着", async () => {
    info = downloaded();
    ipc.overrides.set("cancel_channel_switch", () => waiting());
    await openReady();
    act(() => button(UPDATE_COPY.later).click());
    await flush();
    expect([shell.updatePanelOpen, updater.state.phase, callsOf(ipc, "cancel_channel_switch")]).toEqual([false, { kind: "ready", update: expect.objectContaining({ version: SWITCH.version, switch: true }) }, []]);
  });

  it("「取消切换」丢掉切换包并关面板，偏好不动", async () => {
    info = downloaded();
    ipc.overrides.set("cancel_channel_switch", () => {
      info = waiting();
      return info;
    });
    await openReady();
    act(() => button(UPDATE_COPY.cancelSwitch).click());
    await flush();
    expect(callsOf(ipc, "cancel_channel_switch")).toHaveLength(1);
    expect([shell.updatePanelOpen, updater.state.phase.kind, updater.state.channels?.preference, callsOf(ipc, "set_update_channel")]).toEqual([false, "idle", "beta", []]);
  });

  it("取消切换失败：弹「无法取消切换」，面板与切换包都不动", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    info = downloaded();
    ipc.overrides.set("cancel_channel_switch", () => {
      throw new IpcError("update_busy", "切换包正在安装");
    });
    await openReady();
    act(() => button(UPDATE_COPY.cancelSwitch).click());
    await flush();
    expect(errorToasts()).toEqual([[UPDATE_COPY.cancelSwitchFailed, "切换包正在安装"]]);
    expect([shell.updatePanelOpen, updater.state.phase.kind]).toEqual([true, "ready"]);
    expect(footerButtons()).toEqual([UPDATE_COPY.cancelSwitch, UPDATE_COPY.later, UPDATE_COPY.restartSwitch]);
  });

  it("开始切换：底栏留着原来三个键，「重启并切换」转圈，「取消切换」「稍后」不可用", async () => {
    info = downloaded();
    await openReady();
    act(() => button(UPDATE_COPY.restartSwitch).click());
    await flush();
    expect(callsOf(ipc, "install_update")).toHaveLength(1);
    expect(statusBlocks().map((el) => el.textContent)).toEqual([UPDATE_COPY.installing]);
    expect(button(UPDATE_COPY.restartSwitch).getAttribute("aria-busy")).toBe("true");
    expect([button(UPDATE_COPY.cancelSwitch).disabled, button(UPDATE_COPY.later).disabled]).toEqual([true, true]);
  });
});
