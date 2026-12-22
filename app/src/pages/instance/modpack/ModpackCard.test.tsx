// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { MODPACK_SYNC_COPY } from "../../../copy/modpack-sync";
import { AUTO_FOLLOW_COPY, PACK_LINK_COPY } from "../../../copy/pack-follow";
import { PACK_SOURCE_COPY, unreachableText } from "../../../copy/pack-source";
import { IpcError } from "../../../ipc/errors";
import type { InstanceModpackDto } from "../../../ipc/instances";
import type { ProjectDetail } from "../../../ipc/discover";
import type { ModpackSyncStatusDto, ModpackVersionDto } from "../../../ipc/modpack-sync";
import type { ModpackUpdateCheckDto } from "../../../ipc/modpack";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, useLauncherSelector, type LauncherApi } from "../../../state/launcher";
import { requestModpackVersion, resetPackLinkRequests } from "../../../state/queries/pack-link";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, deferred, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { modpackSyncStatusDto, modpackUpdateCheckDto, modpackVersionDto } from "../../../test/modpack-update";
import type { InstanceSummary } from "../../../domain/adapt";
import { useInstanceOps } from "../ops";
import { MSA_ACCOUNT_URL } from "./card-model";
import { MODPACK_CARD_COPY } from "./copy";
import { ModpackCard, UncheckedModpackCard } from "./ModpackCard";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花整合包";
const PROJECT_ID = "1KVo5zza";
const PAGE_URL = "https://modrinth.com/modpack/fabulously-optimized";
const MODRINTH_PACK: InstanceModpackDto = { platform: "modrinth", project_id: PROJECT_ID, version_id: "fo-641", name: "Fabulously Optimized", version: "6.4.1" };
const FIVE_MINUTES_MS = 5 * 60_000;

/** 平台上的版本表（新到旧）：同一条线上的 6.5.0、当前的 6.4.1、更早的 6.3.0。 */
const VERSIONS: ModpackVersionDto[] = [
  modpackVersionDto(),
  modpackVersionDto({ version: { ...modpackVersionDto().version, version_id: "fo-641", version_number: "6.4.1", date_published: "2026-10-25T00:00:00Z" }, current: true, newer: false }),
  modpackVersionDto({ version: { ...modpackVersionDto().version, version_id: "fo-630", version_number: "6.3.0", date_published: "2026-09-01T00:00:00Z" }, newer: false }),
];

let view: Rendered | undefined;
let nav: NavApi;
let launcher: LauncherApi;
let planned: ModpackVersionDto[];
let plannedHashes: (string | null)[];
let historyOpened: number;
let rollbackOpened: number;

function Probe() {
  nav = useNav();
  launcher = useLauncher();
  return null;
}

/** 照概览页的接法：实例取自状态容器，操作锁取自 useInstanceOps；Modrinth 整合包画可更新的卡，其余画不检查更新的卡。 */
function Harness() {
  const inst = useLauncherSelector((s) => s.instances.find((i) => i.id === ID));
  return inst === undefined ? null : <WithOps inst={inst} />;
}

function WithOps({ inst }: { inst: InstanceSummary }) {
  const ops = useInstanceOps(inst);
  if (inst.modpack === null || inst.modpack.platform === null) return <UncheckedModpackCard inst={inst} />;
  return (
    <ModpackCard
      inst={inst}
      queryId={inst.id}
      ops={ops}
      onPlan={(target, expectedPackHash) => {
        planned.push(target);
        plannedHashes.push(expectedPackHash ?? null);
      }}
      onOpenHistory={() => (historyOpened += 1)}
      onRollback={() => (rollbackOpened += 1)}
    />
  );
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          {children}
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount(modpack: InstanceModpackDto = MODRINTH_PACK, over: Parameters<typeof instanceDto>[1] = {}) {
  const instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.9" }], modpack, isolated: true, ...over })];
  bootOverrides(ipc, { instances, config: configDto() });
  view = render(
    <Providers>
      <Probe />
      <Harness />
    </Providers>,
  );
  await flush();
}

function textOf(node: Node | null | undefined): string {
  const t = node?.textContent;
  if (t === undefined || t === null) throw new Error("节点没有文本内容");
  return t;
}

function card(): HTMLElement {
  const heading = [...document.querySelectorAll("h3")].find((h) => h.textContent === MODPACK_CARD_COPY.title);
  const found = heading?.closest<HTMLElement>('[class*="card"]');
  if (found === undefined || found === null) throw new Error("找不到整合包卡");
  return found;
}

/** 键值表的键，按先后。 */
const labels = () => [...card().querySelectorAll("dt")].map(textOf);

/** 某个键对应的值的文字。 */
function kv(label: string): string {
  const key = [...card().querySelectorAll("dt")].find((dt) => dt.textContent === label);
  if (key === undefined) throw new Error(`整合包卡里没有「${label}」这一行`);
  return textOf(key.nextElementSibling);
}

/** LabelSlot 里此刻显示的那条（其余候选也在 DOM 里，只是看不见）。 */
function shownLabel(root: Element): string {
  return textOf(root.querySelector("[data-current]"));
}

/** 「更新」状态行此刻写的。 */
function statusText(): string {
  const line = card().querySelector("[data-check]");
  if (line === null) throw new Error("整合包卡里没有状态行");
  return shownLabel(line);
}

function statusKind(): string | undefined {
  const line = card().querySelector<HTMLElement>("[data-check]");
  return line === null ? undefined : line.dataset.check;
}

function buttons(): HTMLButtonElement[] {
  return [...card().querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.closest("[inert]") === null);
}

function button(name: string): HTMLButtonElement {
  const found = buttons().find((b) => (b.querySelector("[data-current]") === null ? b.textContent : shownLabel(b)) === name);
  if (found === undefined) throw new Error(`整合包卡里没有「${name}」按钮，现有：${buttons().map((b) => b.textContent).join("、")}`);
  return found;
}

/** 主按钮：「更新到…」或「换到…」；选的就是当前版本时没有。 */
const findPlanButton = () =>
  buttons().find((b) => {
    const slot = b.querySelector("[data-current]");
    return slot !== null && /^(更新到|换到) /.test(textOf(slot));
  });

function planButton(): HTMLButtonElement {
  const found = findPlanButton();
  if (found === undefined) throw new Error("整合包卡里没有主按钮");
  return found;
}

function versionSelect(): HTMLButtonElement {
  const el = card().querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${MODPACK_CARD_COPY.versionLabel}"]`);
  if (el === null) throw new Error("整合包卡里没有目标版本下拉");
  return el;
}

function followSelect(): HTMLButtonElement {
  const el = card().querySelector<HTMLButtonElement>(`[role="combobox"][aria-label="${MODPACK_CARD_COPY.followLabel}"]`);
  if (el === null) throw new Error("整合包卡里没有跟随级别下拉");
  return el;
}

/** 打开着的下拉里的一项（退场中的旧列表不算）。 */
function option(label: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[data-side]:not([data-exiting]) [role="option"]')].find((o) => o.textContent?.startsWith(label));
  if (found === undefined) throw new Error(`下拉里没有「${label}」`);
  return found;
}

/** 看得见的提示条（退场中的带 inert，不算），按先后。 */
const notices = () => [...card().querySelectorAll<HTMLElement>("[data-notice]")].filter((n) => n.closest("[inert]") === null);
const noticeKinds = () => notices().map((n) => n.dataset.notice);

function notice(kind: string): HTMLElement {
  const found = notices().find((n) => n.dataset.notice === kind);
  if (found === undefined) throw new Error(`整合包卡里没有 ${kind} 提示`);
  return found;
}

/** a 在文档里排在 b 之前。 */
function precedes(a: Element, b: Element | null): boolean {
  if (b === null) throw new Error("要比先后的元素不存在");
  return (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("没有打开的确认框");
  return el;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

/** 悬停后关联的提示气泡写着什么：禁用原因放在气泡里。 */
async function reasonOf(el: HTMLElement): Promise<string | null | undefined> {
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  const tipId = el.getAttribute("aria-describedby");
  if (tipId === null) throw new Error(`「${textOf(el)}」悬停后没有关联提示气泡`);
  const reason = document.getElementById(tipId)?.textContent;
  act(() => {
    el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: document.body }));
  });
  return reason;
}

function status(over: Partial<ModpackSyncStatusDto> = {}): ModpackSyncStatusDto {
  return modpackSyncStatusDto(over);
}

function projectDetailDto(pageUrl: string | null): ProjectDetail {
  return {
    platform: "modrinth",
    project_id: PROJECT_ID,
    slug: "fabulously-optimized",
    title: "Fabulously Optimized",
    zh_name: null,
    summary: "",
    body: "",
    body_format: "markdown",
    author: null,
    downloads: 0,
    follows: null,
    icon_url: null,
    gallery: [],
    hue: null,
    categories: [],
    resource_type: "modpack",
    loaders: ["fabric"],
    game_versions: ["1.21.1"],
    date_published: null,
    date_modified: null,
    page_url: pageUrl,
    source_url: null,
    issues_url: null,
    wiki_url: null,
    latest_version: null,
    dependencies: [],
    distribution_allowed: true,
  };
}

beforeAll(async () => {
  await import("../../../ipc/mock");
});

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  planned = [];
  plannedHashes = [];
  historyOpened = 0;
  rollbackOpened = 0;
  ipc.overrides.set("modpack_sync_status", () => status());
  ipc.overrides.set("check_modpack_update", () => modpackUpdateCheckDto({ checked_at_ms: Date.now() - FIVE_MINUTES_MS }));
  ipc.overrides.set("list_modpack_versions", () => VERSIONS);
  ipc.overrides.set("plugin:opener|open_url", () => undefined);
});

afterEach(() => {
  resetPackLinkRequests();
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("Modrinth 整合包卡", () => {
  it("状态读到之前各行的键已在、值位是骨架，不发检查；读到后写出版本、跟随级别、备份与检查结果", async () => {
    const pending = deferred<ModpackSyncStatusDto>();
    ipc.overrides.set("modpack_sync_status", () => pending.promise);
    await mount();
    expect(labels()).toEqual([MODPACK_CARD_COPY.kvVersion, MODPACK_CARD_COPY.kvBackups]);
    expect(card().querySelectorAll('[aria-busy="true"]').length).toBeGreaterThan(0);
    // 不知道跟随级别之前不查，免得「不跟随」的实例先发出一次
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);

    await act(async () => {
      pending.resolve(status());
      await settle(20);
    });
    expect(kv(MODPACK_CARD_COPY.kvVersion)).toBe("6.4.1");
    expect(textOf(followSelect())).toBe(MODPACK_CARD_COPY.follow.prompt);
    expect(kv(MODPACK_CARD_COPY.kvBackups)).toBe(MODPACK_CARD_COPY.backupsNone);
    expect(statusText()).toBe("有新版本 6.5.0");
    expect(textOf(card().querySelector("[data-check]")?.nextElementSibling)).toBe("检查于 5 分钟前");
    expect(callsOf(ipc, "check_modpack_update")).toEqual([{ versionId: ID }]);
    // 打开实例页不取版本表
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([]);
    expect(card().querySelectorAll('[aria-busy="true"]')).toHaveLength(0);
  });

  it("卡头写来源与经过滤的工程名", async () => {
    await mount({ ...MODRINTH_PACK, name: "Microsoft 官方整合包" });
    const subtitle = card().querySelector("h3")?.nextElementSibling;
    expect(textOf(subtitle)).toContain("Modrinth · ");
    expect(textOf(subtitle)).not.toContain("Microsoft");
    expect(subtitle?.querySelector('[data-third-party="text"]')).not.toBeNull();
  });

  it("有新版本：默认选中它，主按钮写「更新到」，点了把这一版交给差异摘要", async () => {
    await mount();
    expect(textOf(versionSelect())).toContain("6.5.0");
    expect(shownLabel(planButton())).toBe("更新到 6.5.0");
    expect(planButton().getAttribute("aria-disabled")).toBeNull();
    await click(planButton());
    expect(planned.map((t) => [t.version.version_id, t.same_line, t.newer])).toEqual([["fo-650", true, true]]);
  });

  it("已是最新：状态行写已是最新版本，默认选中当前版本，不画主按钮；选了别的版本才出现，选回来又收起", async () => {
    ipc.overrides.set("check_modpack_update", () => modpackUpdateCheckDto({ newer: null }));
    await mount();
    expect(statusText()).toBe(MODPACK_CARD_COPY.upToDate);
    expect(textOf(versionSelect())).toContain("6.4.1");
    expect(findPlanButton()).toBeUndefined();

    await click(versionSelect());
    await click(option("6.3.0"));
    expect(shownLabel(planButton())).toBe("换到 6.3.0");
    await click(versionSelect());
    await click(option("6.4.1"));
    expect(findPlanButton()).toBeUndefined();
  });

  it("离线：状态行写无法连接 Modrinth、不写检查时刻，旁边给重试，重试再查一次", async () => {
    let fail = true;
    ipc.overrides.set("check_modpack_update", () => {
      if (fail) throw new IpcError("mod_platform_failed", "无法连接到 api.modrinth.com", { network: "connect" });
      return modpackUpdateCheckDto({ newer: null });
    });
    await mount();
    expect(statusText()).toBe(PACK_SOURCE_COPY.checkFailed("modrinth"));
    expect(statusKind()).toBe("offline");
    expect(textOf(card().querySelector("[data-check]")?.nextElementSibling)).toBe("");
    fail = false;
    await click(button(MODPACK_CARD_COPY.retry));
    expect(callsOf(ipc, "check_modpack_update")).toHaveLength(2);
    expect(statusText()).toBe(MODPACK_CARD_COPY.upToDate);
    expect(buttons().some((b) => b.textContent === MODPACK_CARD_COPY.retry)).toBe(false);
  });

  it("其他错误照原文写，不给重试", async () => {
    ipc.overrides.set("check_modpack_update", () => {
      throw new IpcError("mod_platform_failed", "Modrinth 返回的版本列表无法解析");
    });
    await mount();
    expect(statusText()).toBe("Modrinth 返回的版本列表无法解析");
    expect(buttons().some((b) => b.textContent === MODPACK_CARD_COPY.retry)).toBe(false);
  });

  it("不跟随：打开时不查，状态行写已关闭；点「检查更新」才查这一次，并取版本表", async () => {
    ipc.overrides.set("modpack_sync_status", () => status({ level: "none" }));
    await mount();
    expect(statusText()).toBe(MODPACK_CARD_COPY.checkOff);
    expect(textOf(followSelect())).toBe(MODPACK_CARD_COPY.follow.none);
    expect(callsOf(ipc, "check_modpack_update")).toEqual([]);

    await click(button(MODPACK_CARD_COPY.checkUpdates));
    expect(callsOf(ipc, "check_modpack_update")).toEqual([{ versionId: ID }]);
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([{ id: ID }]);
    expect(statusText()).toBe("有新版本 6.5.0");
  });

  it("「检查更新」重查检查与版本表；重查期间状态行写正在检查，按钮在忙", async () => {
    const second = deferred<ModpackUpdateCheckDto>();
    let calls = 0;
    ipc.overrides.set("check_modpack_update", () => {
      calls += 1;
      return calls === 1 ? modpackUpdateCheckDto({ newer: null }) : second.promise;
    });
    await mount();
    expect(statusText()).toBe(MODPACK_CARD_COPY.upToDate);
    const check = button(MODPACK_CARD_COPY.checkUpdates);
    await click(check);
    expect(statusText()).toBe(MODPACK_CARD_COPY.checking);
    expect(check.getAttribute("aria-busy")).toBe("true");
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([{ id: ID }]);

    await act(async () => {
      second.resolve(modpackUpdateCheckDto());
      await settle(20);
    });
    expect(statusText()).toBe("有新版本 6.5.0");
    expect(check.getAttribute("aria-busy")).toBeNull();
  });

  it("打开下拉才取版本表；选更早的版本时主按钮写「换到」，交出的是版本表里的那一条", async () => {
    await mount();
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([]);
    await click(versionSelect());
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([{ id: ID }]);
    await click(option("6.3.0"));
    expect(shownLabel(planButton())).toBe("换到 6.3.0");
    await click(planButton());
    expect(planned).toEqual([VERSIONS[2]]);
  });

  it("版本表读不出来：下拉照旧可用，下面写原因并给重试", async () => {
    let fail = true;
    ipc.overrides.set("list_modpack_versions", () => {
      if (fail) throw new IpcError("mod_platform_failed", "无法连接到 api.modrinth.com", { network: "timeout" });
      return VERSIONS;
    });
    await mount();
    await click(versionSelect());
    expect(textOf(card().querySelector("[data-versions-error]"))).toContain(PACK_SOURCE_COPY.checkFailed("modrinth"));
    fail = false;
    const retries = buttons().filter((b) => b.textContent === MODPACK_CARD_COPY.retry);
    expect(retries).toHaveLength(1);
    await click(retries[0]);
    expect(callsOf(ipc, "list_modpack_versions")).toHaveLength(2);
  });

  it("跟随级别改成不跟随：写进实例记录，重读状态", async () => {
    let level: ModpackSyncStatusDto["level"] = "prompt";
    ipc.overrides.set("modpack_sync_status", () => status({ level }));
    ipc.overrides.set("set_modpack_follow_level", (args) => {
      level = args.level as ModpackSyncStatusDto["level"];
      return null;
    });
    await mount();
    await click(followSelect());
    await click(option(MODPACK_CARD_COPY.follow.none));
    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([{ id: ID, level: "none" }]);
    expect(callsOf(ipc, "modpack_sync_status").length).toBeGreaterThanOrEqual(2);
    expect(textOf(followSelect())).toBe(MODPACK_CARD_COPY.follow.none);
    expect(statusText()).toBe(MODPACK_CARD_COPY.checkOff);
  });

  it("跟随已暂停（提示）：显示暂停原因与「恢复跟随」，点击后只清暂停、级别不变", async () => {
    let paused: ModpackSyncStatusDto["paused"] = "rollback";
    ipc.overrides.set("modpack_sync_status", () => status({ paused }));
    ipc.overrides.set("set_modpack_follow_level", () => {
      paused = null;
      return null;
    });
    await mount();
    expect(labels()).toEqual([MODPACK_CARD_COPY.kvVersion, MODPACK_CARD_COPY.kvBackups]);
    const pausedRow = card().querySelector<HTMLElement>('[data-follow-paused="rollback"]');
    if (pausedRow === null) throw new Error("整合包卡里没有暂停状态行");
    expect(textOf(pausedRow)).toContain(MODPACK_CARD_COPY.pausedTitle);
    expect(textOf(pausedRow)).toContain(MODPACK_CARD_COPY.pausedReason.rollback);
    expect(textOf(pausedRow)).toContain(MODPACK_CARD_COPY.resumeFollow);
    expect(textOf(pausedRow)).not.toContain(AUTO_FOLLOW_COPY.resumeAuto);

    await click(button(MODPACK_CARD_COPY.resumeFollow));
    expect(callsOf(ipc, "set_modpack_follow_level")).toEqual([{ id: ID, level: "prompt" }]);
    expect(card().querySelector("[data-follow-paused]")).toBeNull();
    expect(textOf(followSelect())).toBe(MODPACK_CARD_COPY.follow.prompt);
  });

  it("卡头提供「复制此版本的链接」并调用 pack_version_link；订阅版本预选请求自动加载版本表并预选对应版本", async () => {
    ipc.overrides.set("pack_version_link", () => ({ url: "https://modrinth.com/modpack/1KVo5zza/version/fo-641#petalfall-pack=0123456789abcdef0123456789abcdef", hashed: true }));
    requestModpackVersion(ID, { versionId: "fo-630", versionLabel: "6.3.0", packHash: null });
    await mount();
    expect(callsOf(ipc, "list_modpack_versions")).toEqual([{ id: ID }]);
    expect(shownLabel(planButton())).toBe("换到 6.3.0");
    await click(button(AUTO_FOLLOW_COPY.copyVersionLink));
    expect(callsOf(ipc, "pack_version_link")).toEqual([{ id: ID }]);
  });

  it("清除备份：先经确认框说清后果，确认后清除全部备份并通知", async () => {
    const backups: ModpackSyncStatusDto["backups"] = {
      pack: [{ backup_id: "fo-backup-630", version: { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null }, bytes: 2 * 1024 * 1024, created_at: 1 }],
      player_bytes: 1024 * 1024,
      total_bytes: 3 * 1024 * 1024,
    };
    ipc.overrides.set("modpack_sync_status", () => status({ backups }));
    ipc.overrides.set("clear_modpack_backups", () => ({ pack: [], player_bytes: 0, total_bytes: 0 }));
    await mount();
    expect(kv(MODPACK_CARD_COPY.kvBackups)).toContain("3.0 MB · 1 个旧版本");

    await click(button(MODPACK_CARD_COPY.clearBackups));
    expect(textOf(dialog())).toContain(MODPACK_CARD_COPY.clearTitle);
    expect(textOf(dialog())).toContain(MODPACK_CARD_COPY.clearBody("3.0 MB"));
    const cancel = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => b.dataset.variant !== "danger");
    if (cancel === undefined) throw new Error("确认框里没有取消键");
    await click(cancel);
    expect(callsOf(ipc, "clear_modpack_backups")).toEqual([]);

    await click(button(MODPACK_CARD_COPY.clearBackups));
    const confirm = dialog().querySelector<HTMLButtonElement>('button[data-variant="danger"]');
    if (confirm === null) throw new Error("确认框里没有清除键");
    await click(confirm);
    expect(callsOf(ipc, "clear_modpack_backups")).toEqual([{ id: ID, which: "all" }]);
    expect(launcher.state.toasts.map((t) => t.title)).toContain(MODPACK_SYNC_COPY.cleared);
  });

  it("没有备份时不给「清除备份」", async () => {
    await mount();
    expect(buttons().some((b) => b.textContent === MODPACK_CARD_COPY.clearBackups)).toBe(false);
  });

  it("有上一版时给「回到上一版」，提示回到哪一版；「更新记录」交给区块", async () => {
    ipc.overrides.set("modpack_sync_status", () => status({ rollback_target: { backup_id: "fo-backup-630", version: { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null } } }));
    await mount();
    const rollback = button(MODPACK_CARD_COPY.rollback);
    expect(await reasonOf(rollback)).toBe(MODPACK_CARD_COPY.rollbackTo("6.3.0"));
    await click(rollback);
    expect(rollbackOpened).toBe(1);
    await click(button(MODPACK_CARD_COPY.history));
    expect(historyOpened).toBe(1);
  });

  it("没有上一版时不给「回到上一版」", async () => {
    await mount();
    expect(buttons().some((b) => b.textContent === MODPACK_CARD_COPY.rollback)).toBe(false);
  });

  it.each([
    ["complete", MODPACK_CARD_COPY.resume, "继续整合包 Fabulously Optimized 中断的操作", "6.4.1 → 6.5.0"],
    ["revert", MODPACK_CARD_COPY.revert, "回到整合包 Fabulously Optimized 中断前的版本", "6.5.0 → 6.4.1"],
  ] as const)("上次的整合包操作未完成：提示排第一，更新与回滚带原因禁用；%s 入队 finish_modpack_update", async (mode, label, title, direction) => {
    const pending: ModpackSyncStatusDto["pending"] = {
      kind: "update",
      from: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null },
      to: { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null },
      created_at: 1,
    };
    ipc.overrides.set("modpack_sync_status", () => status({ pending, rollback_target: { backup_id: "fo-backup-630", version: { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null } } }));
    const running = deferred<never>();
    ipc.overrides.set("finish_modpack_update", () => running.promise);
    await mount();
    expect(noticeKinds()[0]).toBe("unfinished");
    expect(textOf(notice("unfinished"))).toContain(MODPACK_CARD_COPY.unfinishedTitle.update);
    expect(textOf(notice("unfinished"))).toContain(MODPACK_CARD_COPY.unfinishedBody("6.4.1", "6.5.0"));
    expect(await reasonOf(planButton())).toBe(MODPACK_CARD_COPY.pendingLock);
    expect(await reasonOf(button(MODPACK_CARD_COPY.rollback))).toBe(MODPACK_CARD_COPY.pendingLock);

    const action = [...notice("unfinished").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
    if (action === undefined) throw new Error(`未完成提示里没有「${label}」`);
    await click(action);
    const task = launcher.state.tasks.find((t) => t.spec.command === "finish_modpack_update");
    if (task === undefined) throw new Error("没有入队处理中断的任务");
    expect(task.spec.args).toEqual({ id: ID, mode, pendingKind: "update" });
    expect(task.title).toBe(title);
    expect(task.detail).toContain(direction);
    expect(callsOf(ipc, "finish_modpack_update")).toEqual([expect.objectContaining({ id: ID, mode })]);
  });

  it("不知道中断的是哪种操作：标题不说成更新或回滚", async () => {
    const pending: ModpackSyncStatusDto["pending"] = {
      kind: "unknown",
      from: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null },
      to: { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null },
      created_at: 1,
    };
    ipc.overrides.set("modpack_sync_status", () => status({ pending }));
    await mount();
    expect(textOf(notice("unfinished"))).toContain("整合包操作未完成");
    expect(textOf(notice("unfinished"))).toContain(MODPACK_CARD_COPY.unfinishedBody("6.4.1", "6.5.0"));
  });

  it("关了版本隔离：提示给「前往设置」，更新带原因禁用", async () => {
    await mount(MODRINTH_PACK, { isolated: false });
    expect(noticeKinds()).toEqual(["not_isolated"]);
    expect(await reasonOf(planButton())).toBe(MODPACK_CARD_COPY.notIsolated);
    act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
    await flush();
    const go = [...notice("not_isolated").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === MODPACK_CARD_COPY.openSettings);
    if (go === undefined) throw new Error("隔离提示里没有「前往设置」");
    await click(go);
    expect(nav.route).toEqual({ page: "instance", id: ID, tab: "settings" });
  });

  it("当前版本被撤下：危险提示在卡头正下方、常驻保号说明，给微软账户页面的外链；暂停行与检查行不重复原因", async () => {
    ipc.overrides.set("modpack_sync_status", () => status({ paused: "delisted" }));
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "current_missing", checked_at_ms: Date.now() - FIVE_MINUTES_MS, version_id: "fo-641" }));
    await mount();
    const strip = notice("taken_down");
    expect(precedes(strip, card().querySelector("dl"))).toBe(true);
    expect(statusKind()).toBeUndefined();
    expect(textOf(card())).toContain("检查于 5 分钟前");
    expect(textOf(card().querySelector("[data-follow-paused]"))).toBe(`${MODPACK_CARD_COPY.pausedTitle}${MODPACK_CARD_COPY.resumeFollow}`);
    expect(textOf(strip)).toContain(PACK_SOURCE_COPY.takenDownTitle("modrinth"));
    expect(textOf(strip)).toContain(MODPACK_CARD_COPY.takenDownLaunched);
    const open = [...strip.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === MODPACK_CARD_COPY.openAccountPage);
    if (open === undefined) throw new Error("撤下提示里没有「打开微软账户页面」");
    await click(open);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: MSA_ACCOUNT_URL }]);
  });

  it("下架信号记在状态里时不等检查也出撤下提示；发布后被改、作者收起、其他线按优先级至多两条", async () => {
    ipc.overrides.set("modpack_sync_status", () => status({ delisted: { kind: "version", version_id: "fo-641", seen_at: 1 }, modified_versions: ["fo-641"] }));
    ipc.overrides.set("check_modpack_update", () =>
      modpackUpdateCheckDto({ current_listed: false, other_line: { ...modpackVersionDto().version, version_id: "fo-700", version_number: "7.0.0", game_versions: ["1.21.4"] } }),
    );
    await mount();
    expect(noticeKinds()).toEqual(["taken_down", "content_changed"]);
    // 只有红色的那条在键值表之前，其余的还在卡底
    const facts = card().querySelector("dl");
    expect(precedes(notice("taken_down"), facts)).toBe(true);
    expect(precedes(notice("content_changed"), facts)).toBe(false);
  });

  it("撤下提示被未完成与关了隔离挤掉时，暂停行与检查行照写原因", async () => {
    const pending: ModpackSyncStatusDto["pending"] = { kind: "update", from: null, to: { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null }, created_at: 1 };
    ipc.overrides.set("modpack_sync_status", () => status({ paused: "delisted", pending }));
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "current_missing", checked_at_ms: Date.now(), version_id: "fo-641" }));
    await mount(MODRINTH_PACK, { isolated: false });
    expect(noticeKinds()).toEqual(["unfinished", "not_isolated"]);
    expect(statusText()).toBe("在 Modrinth 上未找到当前版本");
    expect(textOf(card().querySelector("[data-follow-paused]"))).toContain(PACK_SOURCE_COPY.pausedDelisted("modrinth"));
  });

  it.each<[string, string, ModpackUpdateCheckDto]>([
    ["撤下", "taken_down", { kind: "current_missing", checked_at_ms: 1, version_id: "fo-641" }],
    ["检出恶意", "platform_malware", { kind: "platform_malware", checked_at_ms: 1, version_id: "fo-641" }],
  ])("回到上一版已经落地、收尾时失败：留着的还是换之前那一版的检查结果，不把上一版说成%s", async (_label, kind, result) => {
    let version = "fo-641";
    ipc.overrides.set("modpack_sync_status", () => status({ current: { version_id: version, version_number: null, name: null, published_at: null } }));
    ipc.overrides.set("check_modpack_update", () => result);
    await mount();
    expect(noticeKinds()).toEqual([kind]);

    ipc.overrides.set("rollback_modpack", () => {
      version = "fo-630";
      throw new IpcError("io", "另一个程序正在使用此文件，进程无法访问");
    });
    await act(async () => {
      await launcher.actions.rollbackModpack({ instanceId: ID, packName: "Fabulously Optimized", fromVersion: "6.4.1", toVersion: "6.3.0", backupId: "bk-630", allowUnlisted: true });
    });
    await flush();
    expect(launcher.state.tasks.map((t) => t.status)).toEqual(["failed"]);
    expect(callsOf(ipc, "check_modpack_update")).toHaveLength(1);
    expect(noticeKinds()).toEqual([]);
    expect(statusKind()).toBeUndefined();
  });

  it("作者收起与其他线有更新的版本", async () => {
    ipc.overrides.set("check_modpack_update", () =>
      modpackUpdateCheckDto({ current_listed: false, other_line: { ...modpackVersionDto().version, version_id: "fo-700", version_number: "7.0.0", game_versions: ["1.21.4"], loaders: ["fabric"] } }),
    );
    await mount();
    expect(noticeKinds()).toEqual(["unlisted", "other_line"]);
    expect(textOf(notice("unlisted"))).toBe(PACK_SOURCE_COPY.unlisted("modrinth"));
    expect(textOf(notice("other_line"))).toBe("此整合包有面向 1.21.4 Fabric 的版本");
  });

  it("整合包状态读不出来：整块换成原因与重试，重试读到后恢复", async () => {
    let fail = true;
    ipc.overrides.set("modpack_sync_status", () => {
      if (fail) throw new IpcError("json_file_invalid", "无法解析 .petalfall/modpack/ledger.json");
      return status();
    });
    await mount();
    expect(textOf(card())).toContain("无法解析 .petalfall/modpack/ledger.json");
    expect(labels()).toEqual([]);
    fail = false;
    await click(button(MODPACK_CARD_COPY.retry));
    expect(kv(MODPACK_CARD_COPY.kvVersion)).toBe("6.4.1");
  });

  it("「在 Modrinth 上查看」以工程详情里的网址打开，只在点按钮时才取详情", async () => {
    ipc.overrides.set("project_detail", () => projectDetailDto(PAGE_URL));
    await mount();
    expect(callsOf(ipc, "project_detail")).toEqual([]);
    await click(button(PACK_SOURCE_COPY.viewOnPlatform("modrinth")));
    expect(callsOf(ipc, "project_detail")).toEqual([{ platform: "modrinth", projectId: PROJECT_ID }]);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: PAGE_URL }]);
  });
  it("CurseForge 整合包：画完整整合包卡，使用 CurseForge 文案并在平台上查看", async () => {
    const cfPack: InstanceModpackDto = { platform: "curseforge", project_id: "925200", version_id: "6001234", name: "All the Mods 10", version: "2.40" };
    ipc.overrides.set("modpack_sync_status", () => status({ platform: "curseforge", project_id: "925200", current: { version_id: "6001234", version_number: "2.40", name: "2.40", published_at: null } }));
    ipc.overrides.set("project_detail", () => projectDetailDto("https://www.curseforge.com/minecraft/modpacks/all-the-mods-10"));
    await mount(cfPack);
    expect(textOf(card())).toContain("CurseForge · All the Mods 10");
    expect(kv(MODPACK_CARD_COPY.kvVersion)).toBe("2.40");
    await click(button("在 CurseForge 上查看"));
    expect(callsOf(ipc, "project_detail")).toEqual([{ platform: "curseforge", projectId: "925200" }]);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10" }]);
  });

  it("CurseForge 缺少密钥时显示更新后可能恢复，不给重试按钮；检出恶意时显示危险停用说明与微软账户链接", async () => {
    const cfPack: InstanceModpackDto = { platform: "curseforge", project_id: "925200", version_id: "6001234", name: "All the Mods 10", version: "2.40" };
    ipc.overrides.set("modpack_sync_status", () => status({ platform: "curseforge", project_id: "925200", current: { version_id: "6001234", version_number: "2.40", name: "2.40", published_at: null } }));
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "unreachable", checked_at_ms: Date.now(), reason: "key_missing" }));
    await mount(cfPack);
    expect(statusText()).toBe(unreachableText("curseforge", "key_missing"));
    expect(buttons().some((b) => b.textContent === MODPACK_CARD_COPY.retry)).toBe(false);

    view?.unmount();
    view = undefined;
    resetRecorder(ipc);
    ipc.overrides.set("modpack_sync_status", () => status({ platform: "curseforge", project_id: "925200", current: { version_id: "6001234", version_number: "2.40", name: "2.40", published_at: null } }));
    ipc.overrides.set("check_modpack_update", (): ModpackUpdateCheckDto => ({ kind: "platform_malware", checked_at_ms: Date.now(), version_id: "6001234" }));
    await mount(cfPack);
    // 标题只在红色提示里写一次，状态行不再重复
    expect(statusKind()).toBeUndefined();
    const strip = notice("platform_malware");
    expect(precedes(strip, card().querySelector("dl"))).toBe(true);
    expect(textOf(strip)).toContain(PACK_SOURCE_COPY.platformMalwareBody);
    expect(textOf(strip)).toContain(PACK_SOURCE_COPY.platformMalwareLaunched);
    const open = [...strip.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === MODPACK_CARD_COPY.openAccountPage);
    if (open === undefined) throw new Error("恶意提示里没有「打开微软账户页面」");
    await click(open);
    expect(callsOf(ipc, "plugin:opener|open_url")).toEqual([{ url: MSA_ACCOUNT_URL }]);
  });

  it("消费 versionRequest 时保留 packHash 展示并在点击更新时透传给 onPlan；若 packHashMatches 为 false 则展示篡改告警并禁用更新", async () => {
    const hash = "0123456789abcdef0123456789abcdef";
    requestModpackVersion(ID, { versionId: "fo-650", versionLabel: "6.5.0", packHash: hash });
    await mount();

    expect(card().querySelector("[data-pack-hash-note]")?.textContent).toBe(PACK_LINK_COPY.requestedHashPending(hash));
    await click(planButton());
    expect(planned).toHaveLength(1);
    expect(plannedHashes).toEqual([hash]);

    // 收到 packHashMatches: false 时，展示篡改告警并禁用更新按钮
    act(() => {
      requestModpackVersion(ID, { versionId: "fo-650", versionLabel: "6.5.0", packHash: hash, packHashMatches: false });
    });
    await flush();
    expect(textOf(card())).toContain(PACK_LINK_COPY.hashMismatchTitle);
    expect(textOf(card())).toContain(PACK_LINK_COPY.requestedHashMismatchBody);
    expect(planButton().getAttribute("aria-disabled")).toBe("true");
    await click(planButton());
    expect(planned).toHaveLength(1);
  });

  it("自动跟随状态下将 status.delay_24h 传给 FollowControls 正确回显并在切换后刷新状态", async () => {
    let delayState = true;
    ipc.overrides.set("modpack_sync_status", () => status({ level: "auto", delay_24h: delayState }));
    ipc.overrides.set("set_auto_follow_delay", (args) => {
      delayState = args.delay24h as boolean;
      return null;
    });
    await mount();

    const toggle = card().querySelector<HTMLButtonElement>('[role="switch"]');
    if (toggle === null) throw new Error("自动跟随模式下缺少 24 小时延迟开关");
    expect(toggle.getAttribute("aria-checked")).toBe("true");

    const beforeStatusCalls = callsOf(ipc, "modpack_sync_status").length;
    await click(toggle);
    expect(callsOf(ipc, "set_auto_follow_delay")).toEqual([{ id: ID, delay24h: false }]);
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(callsOf(ipc, "modpack_sync_status").length).toBeGreaterThan(beforeStatusCalls);
  });
});

describe("不检查更新的整合包卡", () => {
  it("本地文件导入的整合包：写明不检查，没有平台上的页面可看", async () => {
    await mount({ platform: null, project_id: null, version_id: null, name: "自制整合包", version: "1.0" });
    expect(kv(MODPACK_CARD_COPY.kvSource)).toBe("本地文件");
    expect(kv(MODPACK_CARD_COPY.kvUpdate)).toBe("从本地文件导入，不检查更新");
    expect(buttons()).toHaveLength(0);
    for (const cmd of ["check_modpack_update", "modpack_sync_status", "list_modpack_versions"]) expect(callsOf(ipc, cmd)).toEqual([]);
  });
});
