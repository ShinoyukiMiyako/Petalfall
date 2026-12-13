// @vitest-environment jsdom
// @module-tag heavy-page
// 整合包区块跑在假后端上走一遍：从 Modrinth 导入 6.4.1，在卡上选 6.5.0、看差异摘要、确认更新；完成通知的「查看」打开
// 更新记录，再从记录里回到上一版。经实例页渲染，概览插入区块、路由带来的打开记录都走真实的接法。
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../../art/illustrations/test-canvas";
import { TASK_TOAST } from "../../../copy/flows";
import { TOASTS_COPY } from "../../../copy/shell";
import type { InstanceModpackDto } from "../../../ipc/instances";
import { installModpack } from "../../../ipc/modpack";
import { resetMocks } from "../../../ipc/mock";
import { mockGameDir } from "../../../ipc/mock/handlers/config";
import { mockInstanceModpack, mockInstanceSpec, setMockInstanceModpack, setMockInstanceSignedPack } from "../../../ipc/mock/handlers/instances";
import { setMockModpackFault } from "../../../ipc/mock/handlers/modpack-sync";
import { makeMockSignedStatus, setMockSignedStatus } from "../../../ipc/mock/handlers/pack-signed-card";
import { FO_PROJECT_ID } from "../../../ipc/mock/modpack-sync-fixtures";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { Toasts } from "../../../shell/Toasts";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { modpackVersionsKey, type ModpackVersionDto } from "../../../state/queries/modpack";
import { resources } from "../../../state/resource";
import { routeKey } from "../../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, resetRecorder, settle } from "../../../test/launcher";
import { RemoteImageProvider } from "../../../ui/remote-image";
import InstancePage from "../index";
import { MODPACK_CARD_COPY, MODPACK_HISTORY_COPY, MODPACK_PLAN_COPY, MODPACK_ROLLBACK_COPY } from "./copy";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

/** 假后端按整合包名给导入的实例起名。 */
const FO = "Fabulously Optimized";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <Toasts />
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

/** 假后端的步骤一拍一拍走，界面的读取占位也要走过等待期：每轮推一帧，推到条件成立为止，推不到就说明卡在了哪一步。 */
async function until(what: string, done: () => boolean) {
  for (let round = 0; round < 200; round++) {
    if (done()) return;
    await act(async () => {
      await settle(5);
      await vi.advanceTimersByTimeAsync(16);
    });
  }
  throw new Error(`一直没有等到：${what}`);
}

async function open() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: FO, tab: "overview" }));
  await flush();
}

function textOf(node: Node | null | undefined): string {
  const t = node?.textContent;
  if (t === undefined || t === null) throw new Error("节点没有文本内容");
  return t;
}

const live = (el: Element) => el.closest("[inert]") === null;

function card(): HTMLElement {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === MODPACK_CARD_COPY.title && live(h));
  const found = heading?.closest<HTMLElement>('[class*="card"]');
  if (found === undefined || found === null) throw new Error("找不到整合包卡");
  return found;
}

/** 卡上键值表某一行的值。 */
function kv(label: string): string {
  const key = [...card().querySelectorAll("dt")].find((dt) => dt.textContent === label);
  if (key === undefined) throw new Error(`整合包卡里没有「${label}」这一行`);
  return textOf(key.nextElementSibling);
}

/** 按钮此刻写的字：LabelSlot 里只算正在显示的那条。 */
function labelOf(b: HTMLElement): string | null {
  const slot = b.querySelector("[data-current]");
  return slot === null ? b.textContent : slot.textContent;
}

function buttonIn(root: HTMLElement, name: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].filter((b) => live(b) && (b.getAttribute("aria-label") === name || labelOf(b) === name));
  if (found.length !== 1) throw new Error(`「${name}」按钮有 ${found.length} 个`);
  return found[0];
}

function versionSelect(): HTMLElement {
  const el = card().querySelector<HTMLElement>(`[role="combobox"][aria-label="${MODPACK_CARD_COPY.versionLabel}"]`);
  if (el === null) throw new Error("整合包卡里没有目标版本下拉");
  return el;
}

function option(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[data-side]:not([data-exiting]) [role="option"]')].find((o) => o.textContent?.startsWith(label));
  if (found === undefined) throw new Error(`下拉里没有「${label}」`);
  return found;
}

/** 打开着的弹窗（退场中的不算）；没有为 null。 */
function dialogOrNull(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
}

function dialog(): HTMLElement {
  const el = dialogOrNull();
  if (el === null) throw new Error("没有打开的弹窗");
  return el;
}

/** 弹窗标题（aria-labelledby 指向的元素）。 */
function dialogTitle(): string {
  const id = dialog().getAttribute("aria-labelledby");
  return textOf(id === null ? null : document.getElementById(id));
}

function toastAction(title: string): HTMLButtonElement {
  const region = document.querySelector<HTMLElement>(`section[aria-label="${TOASTS_COPY.region}"]`);
  const toast = region === null ? undefined : [...region.querySelectorAll<HTMLElement>("[data-tone]")].find((t) => t.textContent?.includes(title));
  if (toast === undefined) throw new Error(`没有「${title}」通知`);
  return buttonIn(toast, TASK_TOAST.viewAction);
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

const taskOf = (command: string) => launcher.state.tasks.find((t) => t.instanceId === FO && t.spec.command === command);

/** 把假后端里实例的整合包记录换成 modpack，游戏版本与加载器不动。 */
function rebindMockPack(id: string, modpack: InstanceModpackDto) {
  const spec = mockInstanceSpec(id);
  const loader = spec.loader === null || spec.loader_version === null ? null : { kind: spec.loader, version: spec.loader_version };
  setMockInstanceModpack(id, modpack, { mcVersion: spec.mc_version, loader });
}

beforeEach(async () => {
  resetRecorder(ipc);
  resetMocks();
  // 导入在真实定时器下做完：假后端的步骤按 setImmediate 走
  await installModpack("import-fo", mockGameDir(), { kind: "platform", platform: "modrinth", project_id: FO_PROJECT_ID, version_id: "fo-641" }, null, []);
  resetRecorder(ipc);
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(console, "info").mockImplementation(() => undefined);
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("概览的整合包区块", () => {
  it("选版本、看差异摘要、更新；完成通知的「查看」打开更新记录，再从记录回到上一版", async () => {
    await open();
    await until("整合包卡读到状态并查完新版本", () => card().querySelector('[aria-busy="true"]') === null && card().querySelector("[data-check]") !== null);
    expect(kv(MODPACK_CARD_COPY.kvVersion)).toBe("6.4.1");

    // 选版本：打开下拉才取版本表，选同一条线上的 6.5.0
    await click(versionSelect());
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([{ id: FO }]);
    await click(option("6.5.0"));
    await click(buttonIn(card(), MODPACK_CARD_COPY.updateTo("6.5.0")));

    // 差异摘要按假后端的夹具算出：新增 1、更新 3、移除 1，加载器随更新换版本，没有要确认的理由
    expect(dialogTitle()).toBe(MODPACK_PLAN_COPY.titleUpdate);
    await until("差异摘要读到计划", () => dialog().querySelector("dt") !== null);
    const summary = [...dialog().querySelectorAll("dt")].find((dt) => dt.textContent === MODPACK_PLAN_COPY.kvMods);
    expect(textOf(summary?.nextElementSibling)).toBe(MODPACK_PLAN_COPY.modsSummary(1, 3, 1));
    expect(dialog().querySelector("[data-plan-reasons]")).toBeNull();
    await click(buttonIn(dialog(), MODPACK_PLAN_COPY.confirmUpdate));
    expect(callsOf(ipc, "update_modpack")).toEqual([expect.objectContaining({ id: FO, versionId: "fo-650" })]);
    await until("差异摘要关上", () => dialogOrNull() === null);

    // 更新做完：通知标题固定，卡上的版本换成 6.5.0
    await until("更新任务做完", () => taskOf("update_modpack")?.status === "done");
    await until("卡上的版本换成 6.5.0", () => kv(MODPACK_CARD_COPY.kvVersion) === "6.5.0");
    const updated = TASK_TOAST.modpackUpdated(FO, "6.5.0");
    expect(launcher.state.toasts.map((t) => [t.title, t.body])).toContainEqual([updated.title, updated.body]);

    // 通知的「查看」：仍在概览，打开更新记录后把 open 从路由里去掉
    await click(toastAction(updated.title));
    await until("更新记录打开", () => dialogOrNull() !== null && dialogTitle() === MODPACK_HISTORY_COPY.title);
    expect(nav.route).toEqual({ page: "instance", id: FO, tab: "overview" });
    await until("更新记录读到", () => dialog().querySelectorAll("li[data-entry]").length > 0);
    const entries = [...dialog().querySelectorAll<HTMLElement>("li[data-entry]")].filter(live);
    expect(entries).toHaveLength(1);
    expect(textOf(entries[0])).toContain(MODPACK_HISTORY_COPY.entry("6.4.1", "6.5.0"));

    // 记录里点「回到上一版」：先关记录再开回滚确认，两层弹窗不叠着
    await click(buttonIn(dialog(), MODPACK_HISTORY_COPY.rollback));
    expect(document.querySelectorAll('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]')).toHaveLength(1);
    expect(dialogTitle()).toBe(MODPACK_ROLLBACK_COPY.title);
    await until("回滚确认读到状态、版本表与更新记录", () => textOf(dialog()).includes(MODPACK_ROLLBACK_COPY.body("6.5.0", "6.4.1")));
    await click(buttonIn(dialog(), MODPACK_ROLLBACK_COPY.confirm));
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: FO, allowUnlisted: false })]);

    await until("回滚任务做完", () => taskOf("rollback_modpack")?.status === "done");
    await until("卡上的版本回到 6.4.1", () => kv(MODPACK_CARD_COPY.kvVersion) === "6.4.1");
    const rolledBack = TASK_TOAST.modpackRolledBack(FO, "6.4.1");
    expect(launcher.state.toasts.map((t) => [t.title, t.body])).toContainEqual([rolledBack.title, rolledBack.body]);
  });

  it("上一版在卡读到版本表之后被撤下：打开回滚确认时重取版本表，给出撤下提示与勾选，勾了能回去", async () => {
    await open();
    await until("整合包卡读到状态并查完新版本", () => card().querySelector('[aria-busy="true"]') === null && card().querySelector("[data-check]") !== null);
    await click(versionSelect());
    await click(option("6.5.0"));
    await click(buttonIn(card(), MODPACK_CARD_COPY.updateTo("6.5.0")));
    await until("差异摘要读到计划", () => dialog().querySelector("dt") !== null);
    await click(buttonIn(dialog(), MODPACK_PLAN_COPY.confirmUpdate));
    await until("更新任务做完", () => taskOf("update_modpack")?.status === "done");
    await until("卡上的版本换成 6.5.0", () => kv(MODPACK_CARD_COPY.kvVersion) === "6.5.0");
    // 更新落地让版本表失效，卡还订阅着，就地重取：此刻缓存里的版本表还列着 6.4.1
    const cached = () => resources.snapshot(modpackVersionsKey(FO));
    await until("卡重取完版本表", () => cached().status === "ready" && !cached().refreshing);
    expect((cached().data as ModpackVersionDto[]).map((v) => v.version.version_number)).toContain("6.4.1");
    const listedBefore = callsOf(ipc, "list_modpack_versions").length;

    setMockModpackFault({ kind: "taken_down", target: "previous" });
    await click(buttonIn(card(), MODPACK_CARD_COPY.rollback));
    expect(dialogTitle()).toBe(MODPACK_ROLLBACK_COPY.title);
    await until("回滚确认读到状态、版本表与更新记录", () => textOf(dialog()).includes(MODPACK_ROLLBACK_COPY.body("6.5.0", "6.4.1")));
    expect(callsOf(ipc, "list_modpack_versions")).toHaveLength(listedBefore + 1);
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.takenDownTitle("modrinth"));
    const ack = dialog().querySelector<HTMLButtonElement>('button[role="checkbox"]');
    if (ack === null) throw new Error("没有「仍然回到此版本」");
    await click(ack);
    await click(buttonIn(dialog(), MODPACK_ROLLBACK_COPY.confirm));
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: FO, allowUnlisted: true })]);
    await until("回滚任务做完", () => taskOf("rollback_modpack")?.status === "done");
    await until("卡上的版本回到 6.4.1", () => kv(MODPACK_CARD_COPY.kvVersion) === "6.4.1");
  });

  it("本地文件导入的整合包：打开概览时补认一次来源，认出来后换成可更新的卡", async () => {
    const bound = mockInstanceModpack(FO);
    if (bound === null) throw new Error(`${FO} 应有整合包记录`);
    rebindMockPack(FO, { ...bound, platform: null, project_id: null, version_id: null });
    ipc.overrides.set("identify_modpack_origin", () => {
      rebindMockPack(FO, bound);
      return true;
    });

    await open();
    await until("卡换成可更新的那张", () => document.querySelector(`[role="combobox"][aria-label="${MODPACK_CARD_COPY.versionLabel}"]`) !== null);
    expect(callsOf(ipc, "identify_modpack_origin")).toEqual([{ id: FO }]);
  });

  it("实例不是 Modrinth 整合包时，路由带来的打开记录按概览接住后直接从路由里去掉", async () => {
    await open();
    // 假后端的种子实例 1.21 是原版、没有整合包
    act(() => nav.go({ page: "instance", id: "1.21", tab: "mods", open: "modpack-history" }));
    await flush();
    expect(nav.route).toEqual({ page: "instance", id: "1.21", tab: "overview" });
    expect(dialogOrNull()).toBeNull();
  });

  it("签名档实例（signedPack=true 且无 modpack）在概览渲染 SignedPackCard 并挂载重新订阅入口", async () => {
    setMockInstanceSignedPack("1.21", true);
    const signedStatus = makeMockSignedStatus({ applied_serial: 9, seen_serial: 9, seen_version: "1.3.0" });
    setMockSignedStatus("1.21", signedStatus);

    await open();
    act(() => nav.go({ page: "instance", id: "1.21", tab: "overview" }));
    await flush();
    await until("签名档整合包卡读到状态", () => card().querySelector('[data-signed-state="ok"]') !== null);
    expect(card().querySelector("[data-signed-fingerprint]")?.textContent).toBe(signedStatus.signer.fingerprint);
    expect(callsOf(ipc, "get_signed_status")).toContainEqual({ id: "1.21" });
    expect(callsOf(ipc, "pack_gate_check")).toEqual([]);
  });
});
