// @vitest-environment jsdom
// 更新卡的状态行：下载中的已下大小与更新面板按同一个节拍换字，主句里的百分数与进度条同一条平滑逐帧走。
// 更新通道选项块：选了就写、连按方向键每次都写，下载中与已下好时先确认，写失败回到原值。
// 「立即切换到…」一行：何时出现，各判定的说明与按钮，读不了本机数据时改回包的通道，读屏区先空着、点了才写。
import { MotionConfig } from "framer-motion";
import { act, useState, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UPDATE_COPY } from "../../../copy/updater";
import { percent } from "../../../domain/format";
import type { SwitchJudgmentDto, SwitchState } from "../../../ipc/system";
import { COMPLETION_HOLD_S, SPEED_REFRESH_MS } from "../../../lib/progress-display";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { INITIAL_UPDATER_STATE, type DownloadSource, type UpdateInfo, type UpdaterChannels, type UpdaterPhase } from "../../../state/updater/machine";
import { useDownloadHold } from "../../../state/updater/useDownloadHold";
import { deferred, type Deferred } from "../../../test/launcher";
import { keydown, render, SETTLE_FRAMES, stepFrames, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import { Appear } from "../../../ui/Appear";
import s from "../settings.module.css";
import { ChannelPicker, StatusLine, SwitchRow } from "./UpdateCard";
import { switchRowView, updateCardView, type CardContext, type ChannelChangeCost, type ChannelId, type SwitchRowAction } from "./update-view";

/** 外层统一错误处理换成只记下通知的版本：选项块不需要整个状态容器，只要看写失败时报了什么。 */
const reported = vi.hoisted(() => ({ errors: [] as { title: string; body: string }[] }));
vi.mock("../../../shell/useRunner", async (orig) => {
  const mod = await orig<typeof import("../../../shell/useRunner")>();
  const runner: import("../../../shell/useRunner").Runner = (work, title) => mod.runGuarded(work, title, { error: (t, body) => void reported.errors.push({ title: t, body }) });
  return { ...mod, useRunner: () => runner };
});

const MB = 1024 * 1024;
const TOTAL = 10 * MB;
const T0 = 1_730_000_000_000;
const UPDATE: UpdateInfo = { version: "0.3.0", current_version: "0.2.0", notes: null, date: null, channel: "stable", switch: false };
const CTX: CardContext = { checkUpdates: true, skippedVersion: null, now: T0, online: true, gameRunning: false };

let view: Rendered | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  stubResizeObserver();
  stubMatchMedia(false);
  reported.errors = [];
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

function line(bytes: number, totalBytes: number | null = TOTAL, source: DownloadSource | null = null): ReactNode {
  const cardView = updateCardView({ ...INITIAL_UPDATER_STATE, currentVersion: "0.2.0", phase: { kind: "downloading", update: UPDATE, taskId: "t", bytes, totalBytes, source } }, CTX);
  return (
    <OverlayProvider>
      <StatusLine view={cardView} onAction={() => undefined} />
      <OverlayRoot />
    </OverlayProvider>
  );
}

function textOf(className: string): string | null {
  const el = view?.container.querySelector(`.${className}`);
  if (el === null || el === undefined) throw new Error(`状态行里没有 .${className}`);
  return el.textContent;
}

const title = () => textOf(s.updateTitle);
const sub = () => textOf(s.mutedText);

/** 主句里单独成节点、随平滑逐帧换字的百分数；主句不带百分数时为 null。 */
function percentNode(): string | null {
  const nodes = view?.container.querySelectorAll(`.${s.updateTitle} > span`);
  if (nodes === undefined) throw new Error("还没有挂载");
  if (nodes.length > 1) throw new Error(`主句里应当至多一个百分数节点，实为 ${nodes.length} 个`);
  return nodes.length === 0 ? null : nodes[0].textContent;
}

/** 状态行右侧唯一的按钮。 */
function statusButton(): HTMLButtonElement {
  const found = view?.container.querySelector<HTMLButtonElement>(`.${s.updateRow} button`);
  if (found === null || found === undefined) throw new Error("状态行里没有按钮");
  return found;
}

/** 按钮上看得见的文案：文案槽（LabelSlot）里叠着全部候选，看得见的只有标着 data-current 的那条。 */
const buttonLabel = () => (statusButton().querySelector("[data-align] > [data-current]") ?? statusButton()).textContent;

describe("更新卡下载中的次句", () => {
  it("每 100 ms 一条进度：从 0 开始传的第一条立即换上，不停在 0 B；之后已下大小每 500 ms 才换一次，进度停下后最后一条到点补上", () => {
    view = render(line(0));
    expect([title(), sub()]).toEqual(["正在下载 0.3.0 · 0%", "0 B / 10.0 MB"]);
    act(() => void vi.advanceTimersByTime(100));
    view.rerender(line(MB));
    expect(sub()).toBe("1.0 MB / 10.0 MB");
    for (let i = 2; i <= 5; i++) {
      act(() => void vi.advanceTimersByTime(100));
      view.rerender(line(i * MB));
      expect(sub()).toBe("1.0 MB / 10.0 MB");
    }
    // 换上 1 MB 之后间隔满的那一刻换上最近报上来的 5 MB，紧接着到的 6 MB 等下一个间隔
    act(() => void vi.advanceTimersByTime(100));
    expect(sub()).toBe("5.0 MB / 10.0 MB");
    view.rerender(line(6 * MB));
    expect(sub()).toBe("5.0 MB / 10.0 MB");
    act(() => void vi.advanceTimersByTime(SPEED_REFRESH_MS - 1));
    expect(sub()).toBe("5.0 MB / 10.0 MB");
    act(() => void vi.advanceTimersByTime(1));
    expect(sub()).toBe("6.0 MB / 10.0 MB");
  });

  it("换源后从 0 重来与重来后的第一条都立即换上、带上换源说明，主句在总量未知时不带百分数；传到总量立即换上，不差一截", async () => {
    const hk: DownloadSource = { index: 1, count: 4, name: "hk" };
    view = render(line(6 * MB));
    act(() => void vi.advanceTimersByTime(100));
    view.rerender(line(0, null, hk));
    expect([title(), percentNode(), sub()]).toEqual(["正在下载 0.3.0", null, "0 B · 已切换到备用下载源（2/4）"]);
    act(() => void vi.advanceTimersByTime(100));
    view.rerender(line(3 * MB, TOTAL, hk));
    expect(sub()).toBe("3.0 MB / 10.0 MB · 已切换到备用下载源（2/4）");
    act(() => void vi.advanceTimersByTime(100));
    view.rerender(line(4 * MB, TOTAL, hk));
    expect(sub()).toBe("3.0 MB / 10.0 MB · 已切换到备用下载源（2/4）");
    act(() => void vi.advanceTimersByTime(100));
    view.rerender(line(TOTAL, TOTAL, hk));
    expect(sub()).toBe("10.0 MB / 10.0 MB · 已切换到备用下载源（2/4）");
    await stepFrames(SETTLE_FRAMES);
    expect(title()).toBe("正在下载 0.3.0 · 100%");
  });
});

describe("更新卡下载中的主句", () => {
  it("百分数与进度条同一条平滑：新进度到了不当场换字，逐帧走过去，停在上报的值上", async () => {
    view = render(line(0));
    expect([title(), percentNode()]).toEqual(["正在下载 0.3.0 · 0%", "0%"]);
    view.rerender(line(4 * MB));
    // 进度事件约 100 ms 一条，照原样换字一秒跳十次；字等帧走起来才动
    expect(title()).toBe("正在下载 0.3.0 · 0%");
    await stepFrames(3);
    const node = percentNode();
    if (node === null) throw new Error("主句里没有百分数节点");
    const midway = Number.parseInt(node, 10);
    expect(midway).toBeGreaterThan(0);
    expect(midway).toBeLessThan(40);
    await stepFrames(SETTLE_FRAMES);
    expect([title(), percentNode()]).toEqual(["正在下载 0.3.0 · 40%", "40%"]);
  });

  it("换源与新源的第一条进度在同一次渲染里到：百分数从新源的进度起算，不停在上一个源下到的位置", async () => {
    view = render(line(8 * MB));
    expect(percentNode()).toBe("80%");
    view.rerender(line(MB / 2, TOTAL, { index: 1, count: 4, name: "hk" }));
    await stepFrames(2);
    expect(title()).toBe("正在下载 0.3.0 · 5%");
  });

  it("减少动画：百分数不走平滑，下一帧就是上报的值", async () => {
    const reduced = (node: ReactNode) => <MotionConfig reducedMotion="always">{node}</MotionConfig>;
    view = render(reduced(line(0)));
    view.rerender(reduced(line(4 * MB)));
    await stepFrames(1);
    expect(title()).toBe("正在下载 0.3.0 · 40%");
  });
});

describe("更新卡下载完成时的收尾", () => {
  const downloading = (bytes: number, totalBytes: number | null = TOTAL, source: DownloadSource | null = null): UpdaterPhase => ({
    kind: "downloading",
    update: UPDATE,
    taskId: "t",
    bytes,
    totalBytes,
    source,
  });
  const READY: UpdaterPhase = { kind: "ready", update: UPDATE };
  /** 收尾时长内的最后一帧（帧长 16 ms）：再走两帧就过了收尾。 */
  const HOLD_FRAMES = Math.floor((COMPLETION_HOLD_S * 1000) / 16) - 1;

  /** 卡片的状态行照卡片的接法：先过收尾，再按留住的阶段求呈现。 */
  function HeldLine({ phase }: { phase: UpdaterPhase }) {
    const shown = useDownloadHold(phase);
    return <StatusLine view={updateCardView({ ...INITIAL_UPDATER_STATE, currentVersion: "0.2.0", phase: shown.phase }, CTX)} onAction={() => undefined} />;
  }

  function held(phase: UpdaterPhase): ReactNode {
    return (
      <OverlayProvider>
        <HeldLine phase={phase} />
        <OverlayRoot />
      </OverlayProvider>
    );
  }

  it("下载完成：先在原处留一拍，主句的百分数推到 100%、次句换到总量，收尾时长过了才换成已下好", async () => {
    // 最后一条进度停在五成到九成之间的任意一处：后端常在报完最后一条之后几毫秒就报完成，平滑还没追上
    const last = Math.round(TOTAL * (0.5 + Math.random() * 0.4));
    const lastPct = percent(last / TOTAL);
    view = render(held(downloading(0)));
    view.rerender(held(downloading(last)));
    await stepFrames(SETTLE_FRAMES);
    expect(title()).toBe(`正在下载 0.3.0 · ${lastPct}`);
    view.rerender(held(READY));
    // 完成的那一次提交仍是下载中的样子；次句到了总量，立即换上满数
    expect([title(), sub(), buttonLabel()]).toEqual([`正在下载 0.3.0 · ${lastPct}`, "10.0 MB / 10.0 MB", UPDATE_COPY.viewProgress]);
    await stepFrames(HOLD_FRAMES);
    expect([title(), sub(), buttonLabel()]).toEqual(["正在下载 0.3.0 · 100%", "10.0 MB / 10.0 MB", UPDATE_COPY.viewProgress]);
    await stepFrames(2);
    expect([title(), sub(), buttonLabel()]).toEqual([UPDATE_COPY.ready("0.3.0"), UPDATE_COPY.readySub, UPDATE_COPY.restartInstall]);
  });

  it("换过源的下载完成：留住的次句带着换源说明，百分数接着这个源的平滑推满", async () => {
    const hk: DownloadSource = { index: 1, count: 4, name: "hk" };
    view = render(held(downloading(0, null, hk)));
    view.rerender(held(downloading((TOTAL * 3) / 4, TOTAL, hk)));
    await stepFrames(SETTLE_FRAMES);
    view.rerender(held(READY));
    expect([title(), sub()]).toEqual(["正在下载 0.3.0 · 75%", "10.0 MB / 10.0 MB · 已切换到备用下载源（2/4）"]);
    await stepFrames(HOLD_FRAMES);
    expect(title()).toBe("正在下载 0.3.0 · 100%");
  });
});

describe("状态行的按钮", () => {
  const channels: UpdaterChannels = { package_channel: "stable", preference: "stable", relation: "same", channel_heads: [], refused: [], switch: null };
  const statusOf = (phase: UpdaterPhase): ReactNode => (
    <OverlayProvider>
      <StatusLine view={updateCardView({ ...INITIAL_UPDATER_STATE, currentVersion: "0.2.0", channels, phase }, CTX)} onAction={() => undefined} />
      <OverlayRoot />
    </OverlayProvider>
  );
  /** 按钮文案槽里叠着的全部候选；按钮直接写字、没有文案槽时为 null。 */
  const slotOptions = () => {
    const slot = statusButton().querySelector("[data-align]");
    return slot === null ? null : [...slot.children].map((el) => el.textContent);
  };
  const PANEL_GROUP = ["查看更新", "查看进度", "重启并安装", "立即安装", "查看", "重启并切换"];

  it("有新版本、下载中、已下好、退出时安装、安装中之间换阶段：按钮里叠着同一组候选、按最宽的定宽，下载完成换成「重启并安装」时左缘不跳", () => {
    const steps: [UpdaterPhase, string][] = [
      [{ kind: "available", update: UPDATE }, UPDATE_COPY.view],
      [{ kind: "downloading", update: UPDATE, taskId: "t", bytes: MB, totalBytes: TOTAL, source: null }, UPDATE_COPY.viewProgress],
      [{ kind: "ready", update: UPDATE }, UPDATE_COPY.restartInstall],
      [{ kind: "install_on_exit", update: UPDATE }, UPDATE_COPY.installNow],
      [{ kind: "installing", update: UPDATE }, UPDATE_COPY.restartInstall],
    ];
    view = render(statusOf(steps[0][0]));
    const button = statusButton();
    for (const [phase, label] of steps) {
      view.rerender(statusOf(phase));
      // 同一颗按钮原地换字，不重挂
      expect([statusButton() === button, buttonLabel(), slotOptions()]).toEqual([true, label, PANEL_GROUP]);
    }
  });

  it("切换目标的各阶段与普通更新同一组候选：可以切换、下载中、已下好、安装中，再让位给普通更新时，按钮都不换宽度", () => {
    const target: UpdateInfo = { ...UPDATE, version: "0.1.5", channel: "beta", switch: true };
    const steps: [UpdaterPhase, string][] = [
      [{ kind: "available", update: target }, "查看"],
      [{ kind: "downloading", update: target, taskId: "s", bytes: MB, totalBytes: TOTAL, source: null }, "查看进度"],
      [{ kind: "download_failed", update: target, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: null }, "查看"],
      [{ kind: "ready", update: target }, "重启并切换"],
      [{ kind: "installing", update: target }, "重启并切换"],
      [{ kind: "available", update: UPDATE }, "查看更新"],
    ];
    view = render(statusOf(steps[0][0]));
    const button = statusButton();
    for (const [phase, label] of steps) {
      view.rerender(statusOf(phase));
      // 同一颗按钮原地换字，不重挂
      expect([statusButton() === button, buttonLabel(), slotOptions()]).toEqual([true, label, PANEL_GROUP]);
    }
  });

  it("检查一组（检查更新、重试）带刷新图标，不进这组文案槽", () => {
    view = render(statusOf({ kind: "idle" }));
    expect([buttonLabel(), slotOptions()]).toEqual([UPDATE_COPY.check, null]);
  });
});

interface PickerSetup {
  preference: ChannelId;
  packageChannel: ChannelId;
  locked?: boolean;
  /** 此刻改通道会丢掉什么；null 是直接写。 */
  cost?: ChannelChangeCost | null;
}

/** 每次写入的通道与它的结局：由用例逐个放行或拒绝，模拟后端写完才回来。 */
let writes: { channel: ChannelId; done: Deferred<void> }[];

/** 写成功后像更新信息同步回来那样换上新的生效偏好。 */
function Harness({ preference, packageChannel, locked = false, cost = null }: PickerSetup) {
  const [committed, setCommitted] = useState(preference);
  const setChannel = async (channel: ChannelId) => {
    const done = deferred<void>();
    writes.push({ channel, done });
    await done.promise;
    setCommitted(channel);
  };
  return <ChannelPicker preference={committed} packageChannel={packageChannel} locked={locked} costOf={() => cost} setChannel={setChannel} />;
}

function mountPicker(setup: PickerSetup) {
  writes = [];
  view = render(
    <OverlayProvider>
      <Harness {...setup} />
      <OverlayRoot />
    </OverlayProvider>,
  );
}

const flushWrites = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });

const tiles = () => [...document.querySelectorAll<HTMLButtonElement>('[role="radiogroup"] [role="radio"]')];
function tile(title: string): HTMLButtonElement {
  const found = tiles().find((t) => t.textContent?.startsWith(title));
  if (found === undefined) throw new Error(`找不到选项「${title}」`);
  return found;
}
const written = () => writes.map((w) => w.channel);

/** 开着的确认框（退场中的不算：假时钟下退场播不完，节点会留着）。 */
const openDialogs = () => [...document.querySelectorAll<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]')];
function dialogButton(label: string): HTMLButtonElement {
  const found = [...(openDialogs()[0]?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent === label);
  if (found === undefined) throw new Error(`确认框里没有「${label}」`);
  return found;
}

describe("更新通道选项块", () => {
  it("从快到慢列出三条线，各带一句说明；勾选生效的偏好，「当前安装」只标在包的通道上；组的读屏名是「更新通道」", () => {
    mountPicker({ preference: "beta", packageChannel: "dev" });
    const group = document.querySelector('[role="radiogroup"]');
    expect(group?.getAttribute("aria-label")).toBe("更新通道");
    expect(tiles().map((t) => t.textContent)).toEqual([
      "预览版当前安装每次改动后即发布新版本，新内容最先推送，也最可能存在问题",
      "测试版从预览版中选出经过一段时间使用的版本，更稳定，更新较慢",
      "正式版测试版中未再发现问题的版本，最稳定，更新最慢",
    ]);
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    const tags = [...document.querySelectorAll('[data-tone="outline"]')];
    expect(tags.map((t) => [t.textContent, t.closest('[role="radio"]') === tile("预览版")])).toEqual([["当前安装", true]]);
    // 整组一个 Tab 停靠点，落在已选的那一项
    expect(tiles().map((t) => t.tabIndex)).toEqual([-1, 0, -1]);
  });

  it("选更快的线：直接写，不弹确认；写入期间先显示新值，写完就是后端给的值", async () => {
    mountPicker({ preference: "stable", packageChannel: "stable" });
    act(() => tile("测试版").click());
    expect([written(), openDialogs()]).toEqual([["beta"], []]);
    expect(tile("测试版").getAttribute("aria-checked")).toBe("true");
    writes[0].done.resolve();
    await flushWrites();
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
  });

  it("选更慢的线也不另确认：选择本身不装任何东西，代价由状态行写明", async () => {
    mountPicker({ preference: "dev", packageChannel: "dev" });
    act(() => tile("正式版").click());
    expect([written(), openDialogs()]).toEqual([["stable"], []]);
  });

  it("连按方向键：每按一下都写一次偏好，前一次还没写完也照写；首尾循环", async () => {
    mountPicker({ preference: "dev", packageChannel: "dev" });
    act(() => tile("预览版").focus());
    keydown(document.activeElement as Element, "ArrowRight");
    keydown(document.activeElement as Element, "ArrowRight");
    expect(written()).toEqual(["beta", "stable"]);
    expect(document.activeElement).toBe(tile("正式版"));
    keydown(document.activeElement as Element, "ArrowRight");
    expect(written()).toEqual(["beta", "stable", "dev"]);
    expect(openDialogs()).toEqual([]);
    for (const w of writes) w.done.resolve();
    await flushWrites();
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
  });

  it("正在下载时改通道：先确认，正文说取消正在下的那一版，取消键是「继续下载」；继续下载则不写、选项回到原值", async () => {
    mountPicker({ preference: "stable", packageChannel: "stable", cost: { version: "0.3.0", switchChannel: null, downloading: true } });
    const target = tile("测试版");
    act(() => target.focus());
    act(() => target.click());
    expect(written()).toEqual([]);
    const [dialog] = openDialogs();
    expect([dialog.querySelector("h2")?.textContent, dialog.textContent?.includes("正在下载的 0.3.0 将被取消。更改后按测试版检查更新。")]).toEqual(["将更新通道更改为测试版？", true]);
    expect([...dialog.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["继续下载", "更改为测试版"]);
    // 问的时候选项停在要改成的那一项
    expect(target.getAttribute("aria-checked")).toBe("true");

    act(() => dialogButton("继续下载").click());
    await flushWrites();
    expect([written(), openDialogs()]).toEqual([[], []]);
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["false", "false", "true"]);
    // 焦点经焦点归还回到刚才那一块
    expect(document.activeElement).toBe(target);
  });

  it("正在下载时确认改通道：这时才写，写完换成新值", async () => {
    mountPicker({ preference: "stable", packageChannel: "stable", cost: { version: "0.3.0", switchChannel: null, downloading: true } });
    act(() => tile("预览版").click());
    act(() => dialogButton("更改为预览版").click());
    expect(written()).toEqual(["dev"]);
    expect(tile("预览版").getAttribute("aria-checked")).toBe("true");
    writes[0].done.resolve();
    await flushWrites();
    expect(openDialogs()).toEqual([]);
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
  });

  it("已下好时改通道：正文说丢掉下好的那一版，取消键是「取消」，取消则选项回到原值", async () => {
    mountPicker({ preference: "beta", packageChannel: "beta", cost: { version: "1.0.0-beta.4", switchChannel: null, downloading: false } });
    act(() => tile("正式版").click());
    const [dialog] = openDialogs();
    expect(dialog.querySelector("h2")?.textContent).toBe("将更新通道更改为正式版？");
    expect(dialog.textContent).toContain("已下载的 1.0.0-beta.4 将被丢弃。更改后按正式版检查更新。");
    expect([...dialog.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["取消", "更改为正式版"]);
    act(() => dialogButton("取消").click());
    await flushWrites();
    expect([written(), tiles().map((t) => t.getAttribute("aria-checked"))]).toEqual([[], ["false", "true", "false"]]);
  });

  it("确认过、还在取消下载的写入期间再改：不再问一遍，照写", async () => {
    mountPicker({ preference: "stable", packageChannel: "stable", cost: { version: "0.3.0", switchChannel: null, downloading: true } });
    act(() => tile("测试版").click());
    act(() => dialogButton("更改为测试版").click());
    await flushWrites();
    act(() => tile("预览版").click());
    expect(written()).toEqual(["beta", "dev"]);
    expect(openDialogs()).toEqual([]);
  });

  it("安装中整组不可用：点了不写", () => {
    mountPicker({ preference: "stable", packageChannel: "stable", locked: true });
    expect(tiles().map((t) => t.disabled)).toEqual([true, true, true]);
    act(() => tile("测试版").click());
    expect(written()).toEqual([]);
  });

  it("写失败：选项回到原值，按设置项的写法报「无法保存「更新通道」」与原因", async () => {
    mountPicker({ preference: "stable", packageChannel: "stable" });
    act(() => tile("测试版").click());
    writes[0].done.reject(new Error("写不进配置"));
    await flushWrites();
    expect(reported.errors).toEqual([{ title: "无法保存「更新通道」", body: "写不进配置" }]);
    expect(tiles().map((t) => t.getAttribute("aria-checked"))).toEqual(["false", "false", "true"]);
  });

  it("已下好的是切换包：确认框正文里的版本带着它所属的通道", () => {
    mountPicker({ preference: "beta", packageChannel: "dev", cost: { version: "1.0.0-beta.5", switchChannel: "beta", downloading: false } });
    act(() => tile("预览版").click());
    expect(openDialogs()[0]?.textContent).toContain("已下载的测试版 1.0.0-beta.5 将被丢弃。更改后按预览版检查更新。");
    expect(written()).toEqual([]);
  });
});

describe("「立即切换到…」一行", () => {
  const CURRENT = "1.0.0-dev.60";
  const DEV_WAITS_BETA: UpdaterChannels = { package_channel: "dev", preference: "beta", relation: "waiting", channel_heads: [], refused: [], switch: null };
  const BETA5: UpdateInfo = { version: "1.0.0-beta.5", current_version: CURRENT, notes: null, date: null, channel: "beta", switch: true };
  const judged = (stateOf: SwitchState, version: string | null = "1.0.0-beta.5"): SwitchJudgmentDto => ({ target_channel: "beta", state: stateOf, version, date: null });

  interface RowSetup {
    phase?: UpdaterPhase;
    judgment: SwitchJudgmentDto | null;
    online?: boolean;
    judging?: boolean;
  }

  let actions: SwitchRowAction[];

  /** 照卡片的接法：按状态求这一行，有就放进 Appear，没有就收起。 */
  function RowHarness({ phase = { kind: "idle" }, judgment, online = true, judging = false }: RowSetup) {
    const row = switchRowView({ ...INITIAL_UPDATER_STATE, currentVersion: CURRENT, channels: { ...DEV_WAITS_BETA, switch: judgment }, phase }, { online, judging });
    return <Appear>{row !== null && <SwitchRow key="switch" view={row} onAction={(action) => actions.push(action)} />}</Appear>;
  }

  const rowOf = (setup: RowSetup): ReactNode => (
    <OverlayProvider>
      <RowHarness {...setup} />
      <OverlayRoot />
    </OverlayProvider>
  );

  function mountRow(setup: RowSetup) {
    actions = [];
    view = render(rowOf(setup));
  }

  /** 在场的那一行（退场中的带 inert，假时钟下退场播不完，节点会留着）。 */
  const liveRows = () => [...document.querySelectorAll<HTMLElement>(`.${s.switchRow}`)].filter((row) => row.closest("[inert]") === null);
  function row(): HTMLElement {
    const rows = liveRows();
    if (rows.length !== 1) throw new Error(`应当恰好一行「立即切换到…」，实为 ${rows.length} 行`);
    return rows[0];
  }
  function rowButton(): HTMLButtonElement {
    const found = row().querySelector<HTMLButtonElement>("button");
    if (found === null) throw new Error("那一行里没有按钮");
    return found;
  }
  const titleText = () => row().querySelector('[id$="-title"]')?.textContent;
  const description = () => row().querySelector('[id$="-desc"]')?.textContent;
  const label = () => rowButton().querySelector("[data-align] > [data-current]")?.textContent;
  const slot = () => [...(rowButton().querySelector("[data-align]")?.children ?? [])].map((el) => el.textContent);
  const status = () => row().querySelector('[role="status"]');

  /** 指针移到按钮上，等提示气泡出来，交回气泡里的原因。 */
  async function hoverReason(): Promise<string | null | undefined> {
    const host = rowButton().closest("[data-tooltip-host]");
    if (host === null) throw new Error("按钮外面没有提示宿主");
    act(() => {
      host.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    return document.querySelector('[role="tooltip"]')?.textContent;
  }

  it("等待中、有判定时出现；出现普通更新、目标通道追上来时收起，判定换回来又出现", () => {
    mountRow({ judgment: judged("ready") });
    expect([titleText(), label()]).toEqual(["立即切换到测试版", "切换到测试版…"]);
    view?.rerender(rowOf({ phase: { kind: "available", update: { ...BETA5, version: "1.0.0", channel: "stable", switch: false } }, judgment: judged("ready") }));
    expect(liveRows()).toEqual([]);
    view?.rerender(rowOf({ judgment: judged("caught_up") }));
    expect(liveRows()).toEqual([]);
    view?.rerender(rowOf({ judgment: judged("unknown", null) }));
    expect([titleText(), description()]).toEqual(["立即切换到测试版", "将安装测试版的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。"]);
  });

  it.each([
    { name: "ready", judgment: judged("ready"), desc: "将安装测试版 1.0.0-beta.5，此版本比当前安装的 1.0.0-dev.60 旧。账户与游戏文件将保留。", reason: null },
    { name: "unknown", judgment: judged("unknown", null), desc: "将安装测试版的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。", reason: null },
    { name: "check_failed", judgment: judged("check_failed", null), desc: "上次检查未能获取测试版的当前版本。", reason: null },
    { name: "not_published", judgment: judged("not_published", null), desc: "测试版暂无可切换的版本。", reason: "测试版暂无可切换的版本" },
    { name: "below_floor", judgment: judged("below_floor", "1.0.0-beta.3"), desc: "测试版的更新源尚未同步。请稍后重试。", reason: "更新源尚未同步" },
    { name: "target_unsupported", judgment: judged("target_unsupported", "1.0.0-beta.2"), desc: "测试版当前的 1.0.0-beta.2 不支持直接切换，需要等待测试版发布下一个版本。", reason: "此版本不支持直接切换" },
  ])("判定 $name：说明照判定写，按钮「切换到测试版…」；挡住切换的判定带原因不可用，点了不发动作", async ({ judgment, desc, reason }) => {
    mountRow({ judgment });
    expect([description(), label(), slot()]).toEqual([desc, "切换到测试版…", ["切换到测试版…", "更改为预览版"]]);
    // 按钮的描述指向这一句说明：聚焦按钮时读屏连同说明一起念
    expect(rowButton().getAttribute("aria-describedby")?.split(" ")).toContain(row().querySelector('[id$="-desc"]')?.id);
    act(() => rowButton().click());
    if (reason === null) {
      expect([rowButton().getAttribute("aria-disabled"), actions]).toEqual([null, ["prepare"]]);
    } else {
      expect([rowButton().getAttribute("aria-disabled"), actions]).toEqual(["true", []]);
      expect(await hoverReason()).toBe(reason);
    }
  });

  it("断网时能去判定的按钮不可用，原因是联网后才能使用；说明不变", async () => {
    mountRow({ judgment: judged("ready"), online: false });
    expect(description()).toBe("将安装测试版 1.0.0-beta.5，此版本比当前安装的 1.0.0-dev.60 旧。账户与游戏文件将保留。");
    act(() => rowButton().click());
    expect(actions).toEqual([]);
    expect(await hoverReason()).toBe("联网后才能使用");
  });

  it("读不了本机数据：说明给出出路，按钮原地换成「更改为预览版」、宽度不变，断网也能点，点了是改回包的通道", () => {
    mountRow({ judgment: judged("ready") });
    const button = rowButton();
    view?.rerender(rowOf({ judgment: judged("data_too_new"), online: false }));
    expect(rowButton()).toBe(button);
    expect([description(), label(), slot(), rowButton().getAttribute("aria-disabled")]).toEqual([
      "测试版 1.0.0-beta.5 无法读取本机数据，当前无法切换。如需继续接收更新，可将更新通道更改为预览版。",
      "更改为预览版",
      ["切换到测试版…", "更改为预览版"],
      null,
    ]);
    act(() => rowButton().click());
    expect(actions).toEqual(["change_back"]);
    // 改回去不是判定，读屏区不写
    expect(status()?.textContent).toBe("");
  });

  it("读屏区先挂上、空着；点了「切换到…」转圈时念在查哪条线，判定到了改念新的说明，区域本身不重挂", () => {
    mountRow({ judgment: judged("unknown", null) });
    const region = status();
    expect([region?.textContent, region?.classList.contains("sk-sr-only")]).toEqual(["", true]);
    act(() => rowButton().click());
    expect(actions).toEqual(["prepare"]);
    view?.rerender(rowOf({ phase: { kind: "checking" }, judgment: judged("unknown", null), judging: true }));
    expect([status(), status()?.textContent, rowButton().getAttribute("aria-busy")]).toEqual([region, "正在获取测试版的当前版本…", "true"]);
    view?.rerender(rowOf({ judgment: judged("below_floor", "1.0.0-beta.3") }));
    expect([status(), status()?.textContent, rowButton().getAttribute("aria-busy")]).toEqual([region, "测试版的更新源尚未同步。请稍后重试。", null]);
  });

  it("别处发起的检查进行中：按钮不可用，原因是检查完成后才能切换", async () => {
    mountRow({ phase: { kind: "checking" }, judgment: judged("ready") });
    act(() => rowButton().click());
    expect(actions).toEqual([]);
    expect(await hoverReason()).toBe("正在检查更新，完成后才能切换");
  });

  it("切换的各个阶段里：按钮打开更新面板，读不了本机数据的判定下也一样", () => {
    for (const phase of [
      { kind: "available", update: BETA5 },
      { kind: "download_failed", update: BETA5, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" },
      { kind: "ready", update: BETA5 },
    ] satisfies UpdaterPhase[]) {
      mountRow({ phase, judgment: judged("data_too_new") });
      expect(label()).toBe("切换到测试版…");
      act(() => rowButton().click());
      expect(actions).toEqual(["open_panel"]);
      view?.unmount();
    }
    view = undefined;
  });
});
