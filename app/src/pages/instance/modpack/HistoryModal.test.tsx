// @vitest-environment jsdom
// 整合包更新记录弹窗：关着不读记录；空态；点开一行看这次改了什么；版本号与 Mod 名经第三方文字过滤；底栏的「回到上一版」
// 与「改用整合包的配置」。
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { SIGNED_SYNC_NOTICE_COPY } from "../../../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { instanceFromDto } from "../../../domain/adapt";
import type { ModpackHistoryEntryDto, ModpackSyncStatusDto } from "../../../ipc/modpack-sync";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { render, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { callsOf, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { modpackHistoryEntryDto, modpackSyncStatusDto } from "../../../test/modpack-update";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY, MODPACK_HISTORY_COPY } from "./copy";
import { HistoryModal } from "./HistoryModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "Fabulously Optimized";
const NOW = Date.UTC(2026, 10, 21, 10, 0);
const INST = instanceFromDto(
  instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-650", name: "Fabulously Optimized", version: "6.5.0" } }),
  { pins: [], busyTaskInstanceIds: new Set() },
);
const V641 = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-10-25T00:00:00Z" };
const V650 = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T00:00:00Z" };
/** 更新到 6.5.0 之后：可以回到 6.4.1。 */
const AFTER_UPDATE = modpackSyncStatusDto({ current: V650, rollback_target: { backup_id: "fo-backup-641", version: V641 } });

let setOpen: (open: boolean) => void;
let onRollback: Mock<() => void>;
let onAdopt: Mock<() => void>;

function Harness({ initiallyOpen, rollbackLock }: { initiallyOpen: boolean; rollbackLock?: string }) {
  const [open, set] = useState(initiallyOpen);
  setOpen = set;
  return <HistoryModal open={open} inst={INST} queryId={ID} rollbackLock={rollbackLock} onClose={() => set(false)} onRollback={() => onRollback()} onAdopt={() => onAdopt()} />;
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function mount({
  history,
  status = AFTER_UPDATE,
  adoptable = [],
  open = true,
  rollbackLock,
}: {
  history: ModpackHistoryEntryDto[];
  status?: ModpackSyncStatusDto;
  adoptable?: string[];
  open?: boolean;
  rollbackLock?: string;
}) {
  ipc.overrides.set("modpack_update_history", () => history);
  ipc.overrides.set("modpack_sync_status", () => status);
  ipc.overrides.set("modpack_adoptable_files", () => adoptable);
  render(
    <OverlayProvider>
      <Harness initiallyOpen={open} rollbackLock={rollbackLock} />
      <OverlayRoot />
    </OverlayProvider>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((d) => d.closest("[inert]") === null);
  if (found === undefined) throw new Error("更新记录弹窗没有打开");
  return found;
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

/** 在场的记录行（退场中的带 inert）。 */
const entries = () => [...dialog().querySelectorAll<HTMLElement>("li[data-entry]")].filter((li) => li.closest("[inert]") === null);

function toggleOf(entry: HTMLElement): HTMLButtonElement | null {
  return entry.querySelector<HTMLButtonElement>(":scope > button[aria-expanded]");
}

function footerButton(name: string): HTMLButtonElement | undefined {
  return [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => textOf(b) === name);
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  onRollback = vi.fn();
  onAdopt = vi.fn();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("更新记录弹窗", () => {
  it("关着时不读记录，打开才读", async () => {
    await mount({ history: [modpackHistoryEntryDto()], open: false });
    expect(callsOf(ipc, "modpack_update_history")).toEqual([]);
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    act(() => setOpen(true));
    await flush();
    expect(callsOf(ipc, "modpack_update_history")).toEqual([{ id: ID }]);
    expect(entries()).toHaveLength(1);
  });

  it("没有记录时显示空态", async () => {
    await mount({ history: [] });
    expect(textOf(dialog())).toContain(MODPACK_HISTORY_COPY.empty);
    expect(entries()).toEqual([]);
  });

  it("每条一行：种类、来回两版与相对时刻；点开展开这次的变更与加载器变化，再点收起", async () => {
    await mount({ history: [modpackHistoryEntryDto({ id: "h-2", kind: "rollback", from: V650, to: V641, at: NOW - 60_000, added: [], removed: [], updated: [] }), modpackHistoryEntryDto()] });
    const [rollback, update] = entries();
    expect(textOf(rollback)).toContain(MODPACK_HISTORY_COPY.kind.rollback);
    expect(textOf(rollback)).toContain("6.5.0 → 6.4.1");
    expect(textOf(rollback)).toContain("1 分钟前");
    expect(textOf(update)).toContain(MODPACK_HISTORY_COPY.kind.update);

    const toggle = toggleOf(update);
    if (toggle === null) throw new Error("更新记录那一行不能展开");
    expect(toggle.getAttribute("aria-label")).toBe(MODPACK_HISTORY_COPY.expand("6.4.1 → 6.5.0"));
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(update.querySelector("[data-section]")).toBeNull();

    act(() => toggle.click());
    await flush();
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const sections = [...update.querySelectorAll<HTMLElement>("[data-section]")].map((s) => s.dataset.section);
    expect(sections).toEqual(["added", "updated", "removed", "bundled", "kept"]);
    expect(textOf(update)).toContain(MODPACK_HISTORY_COPY.loader("0.16.9", "0.16.10"));
    expect(textOf(update)).toContain("Sodium Extra");
    expect(textOf(update)).toContain(MODPACK_CHANGES_COPY.keptNote);
    // 另一条没跟着展开
    expect(rollback.querySelector("[data-section]")).toBeNull();

    act(() => toggle.click());
    await flush();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect([...update.querySelectorAll("[data-section]")].filter((s) => s.closest("[inert]") === null)).toEqual([]);
  });

  it("只有两端版本的记录不给展开", async () => {
    const revert = modpackHistoryEntryDto({
      kind: "revert",
      from: V650,
      to: V641,
      loader_to: { kind: "fabric", version: "0.16.9" },
      added: [],
      updated: [],
      removed: [],
      bundled_changed: [],
      soft_kept: [],
    });
    await mount({ history: [revert] });
    const [row] = entries();
    expect(textOf(row)).toContain(MODPACK_HISTORY_COPY.kind.revert);
    expect(toggleOf(row)).toBeNull();
  });

  it("中断后未处理的文件在详情里单列一区", async () => {
    await mount({ history: [modpackHistoryEntryDto({ kind: "finish", added: [], updated: [], removed: [], bundled_changed: [], soft_kept: [], unlinked: ["config/sodium-options.json"] })] });
    const [row] = entries();
    const toggle = toggleOf(row);
    if (toggle === null) throw new Error("带未处理文件的记录不能展开");
    act(() => toggle.click());
    await flush();
    expect([...row.querySelectorAll<HTMLElement>("[data-section]")].map((s) => s.dataset.section)).toEqual(["unlinked"]);
    expect(textOf(row)).toContain(MODPACK_CHANGES_COPY.unlinkedNote);
  });

  it("留着服主更新说明的记录：只有两端版本也能展开，说明排在详情最前面、换行保留", async () => {
    const bare = { loader_to: { kind: "fabric" as const, version: "0.16.9" }, added: [], updated: [], removed: [], bundled_changed: [], soft_kept: [] };
    await mount({ history: [modpackHistoryEntryDto({ ...bare, update_notes: "新增 helper\n\n修复进服崩溃" })] });
    const [row] = entries();
    const toggle = toggleOf(row);
    if (toggle === null) throw new Error("留着更新说明的记录不能展开");
    act(() => toggle.click());
    await flush();
    const notes = row.querySelector("[data-update-notes]");
    expect(notes?.textContent).toContain(SIGNED_SYNC_NOTICE_COPY.notesTitle);
    expect(notes?.querySelector("p")?.textContent).toBe("新增 helper\n\n修复进服崩溃");
    expect(notes?.parentElement?.firstElementChild).toBe(notes);
  });

  it("版本号与 Mod 名经第三方文字过滤：登录地址整段隐藏，冒充字样隐去", async () => {
    const entry = modpackHistoryEntryDto({
      to: { ...V650, version_number: "6.5.0 aka.ms/remoteconnect" },
      added: [{ path: "mods/fabulously-optimized-mod-042.jar", project_id: "x", title: "Microsoft Helper", provenance: "bundled" }],
    });
    await mount({ history: [entry] });
    const [row] = entries();
    expect(textOf(row)).toContain(`6.4.1 → ${THIRD_PARTY_COPY.hidden}`);
    expect(textOf(row)).not.toContain("aka.ms");

    const toggle = toggleOf(row);
    if (toggle === null) throw new Error("更新记录那一行不能展开");
    expect(toggle.getAttribute("aria-label")).toBe(MODPACK_HISTORY_COPY.expand(`6.4.1 → ${THIRD_PARTY_COPY.hidden}`));
    act(() => toggle.click());
    await flush();
    const added = row.querySelector<HTMLElement>('[data-section="added"]');
    if (added === null) throw new Error("没有新增的 Mod 分区");
    expect(textOf(added)).not.toContain("Microsoft");
    expect(textOf(added)).toContain(THIRD_PARTY_COPY.authored);
    expect(textOf(added)).toContain(MODPACK_CHANGES_COPY.fromPack);
  });

  it("有可回的上一版时底栏给「回到上一版」，点了交给区块", async () => {
    await mount({ history: [modpackHistoryEntryDto()] });
    const button = footerButton(MODPACK_HISTORY_COPY.rollback);
    if (button === undefined) throw new Error("底栏没有「回到上一版」");
    act(() => button.click());
    expect(onRollback).toHaveBeenCalledTimes(1);
  });

  it("此刻不能回滚时「回到上一版」带原因禁用，点了不动", async () => {
    await mount({ history: [modpackHistoryEntryDto()], rollbackLock: MODPACK_CARD_COPY.pendingLock });
    const button = footerButton(MODPACK_HISTORY_COPY.rollback);
    if (button === undefined) throw new Error("底栏没有「回到上一版」");
    expect(button.getAttribute("aria-disabled")).toBe("true");
    act(() => button.click());
    expect(onRollback).not.toHaveBeenCalled();
  });

  it("没有可回的上一版时不出现「回到上一版」", async () => {
    await mount({ history: [modpackHistoryEntryDto()], status: modpackSyncStatusDto({ rollback_target: null }) });
    expect(entries()).toHaveLength(1);
    expect(footerButton(MODPACK_HISTORY_COPY.rollback)).toBeUndefined();
    expect(footerButton(MODPACK_HISTORY_COPY.close)).toBeDefined();
  });

  it("有可改用的配置时底栏给「改用整合包的配置」，点了交给区块", async () => {
    await mount({ history: [modpackHistoryEntryDto()], adoptable: ["config/sodium-options.json"] });
    expect(callsOf(ipc, "modpack_adoptable_files")).toEqual([{ id: ID }]);
    const button = footerButton(MODPACK_HISTORY_COPY.adopt);
    if (button === undefined) throw new Error("底栏没有「改用整合包的配置」");
    act(() => button.click());
    expect(onAdopt).toHaveBeenCalledTimes(1);
  });

  it("没有可改用的配置时不出现「改用整合包的配置」", async () => {
    await mount({ history: [modpackHistoryEntryDto()] });
    expect(footerButton(MODPACK_HISTORY_COPY.rollback)).toBeDefined();
    expect(footerButton(MODPACK_HISTORY_COPY.adopt)).toBeUndefined();
  });
});
