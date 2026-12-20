// @vitest-environment jsdom
// 回到上一版的确认弹窗：正常回滚的入队参数；上一版不在版本列表中、连不上平台确认不了时都必须勾「仍然回到此版本」，
// 勾了才带 allowUnlisted: true；实例占着时确认键带原因禁用。
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { instanceFromDto, type InstanceSummary } from "../../../domain/adapt";
import { IpcError } from "../../../ipc/errors";
import type { InstanceDto } from "../../../ipc/instances";
import type { ModpackHistoryEntryDto, ModpackSyncStatusDto, ModpackVersionDto } from "../../../ipc/modpack-sync";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { LauncherProvider } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { modpackHistoryEntryDto, modpackSyncStatusDto, modpackVersionDto } from "../../../test/modpack-update";
import { MODPACK_CARD_COPY, MODPACK_ROLLBACK_COPY } from "./copy";
import { RollbackModal } from "./RollbackModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "Fabulously Optimized";
const DTO: InstanceDto = instanceDto(ID, {
  loaders: [{ kind: "fabric", version: "0.16.10" }],
  modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-650", name: "Fabulously Optimized", version: "6.5.0" },
});
const INST = instanceFromDto(DTO, { pins: [], busyTaskInstanceIds: new Set() });
const CURSEFORGE_INST = instanceFromDto(
  instanceDto(ID, {
    loaders: [{ kind: "fabric", version: "0.16.10" }],
    modpack: { platform: "curseforge", project_id: "925200", version_id: "fo-650", name: "Fabulously Optimized", version: "6.5.0" },
  }),
  { pins: [], busyTaskInstanceIds: new Set() },
);
const V641 = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-10-25T00:00:00Z" };
const V650 = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T00:00:00Z" };
const BACKUP_ID = "fo-backup-641";
/** 更新到 6.5.0 之后：可以回到 6.4.1。 */
const AFTER_UPDATE = modpackSyncStatusDto({ current: V650, rollback_target: { backup_id: BACKUP_ID, version: V641 } });

const CURRENT_ROW = modpackVersionDto({ current: true, newer: false });
const PREVIOUS_ROW = modpackVersionDto({
  version: { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", release_channel: "release", date_published: "2026-10-25T00:00:00Z", game_versions: ["1.21.1"], loaders: ["fabric"] },
  newer: false,
});
/** 留下这份备份的那次更新：更新了 3 个 Mod，回去后它们变旧。 */
const UPDATE_RECORD = modpackHistoryEntryDto({ backup_ids: [BACKUP_ID] });

let onClose: Mock<() => void>;

function Harness({ lock, inst }: { lock?: string; inst: InstanceSummary }) {
  const [open, setOpen] = useState(true);
  return (
    <RollbackModal
      open={open}
      inst={inst}
      queryId={ID}
      lock={lock}
      onClose={() => {
        onClose();
        setOpen(false);
      }}
    />
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

interface Setup {
  status?: ModpackSyncStatusDto;
  versions?: ModpackVersionDto[] | Error;
  history?: ModpackHistoryEntryDto[];
  lock?: string;
  inst?: InstanceSummary;
}

async function mount({ status = AFTER_UPDATE, versions = [CURRENT_ROW, PREVIOUS_ROW], history = [UPDATE_RECORD], lock, inst = INST }: Setup = {}) {
  ipc.overrides.set("modpack_sync_status", () => status);
  ipc.overrides.set("list_modpack_versions", () => {
    if (versions instanceof Error) throw versions;
    return versions;
  });
  ipc.overrides.set("modpack_update_history", () => history);
  render(
    <LauncherProvider>
      <OverlayProvider>
        <Harness lock={lock} inst={inst} />
        <OverlayRoot />
      </OverlayProvider>
    </LauncherProvider>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((d) => d.closest("[inert]") === null);
  if (found === undefined) throw new Error("回滚确认弹窗没有打开");
  return found;
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function confirmButton(): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => textOf(b) === MODPACK_ROLLBACK_COPY.confirm);
  if (found === undefined) throw new Error("没有「回滚」按钮");
  return found;
}

const ackBox = () => dialog().querySelector<HTMLButtonElement>('button[role="checkbox"]');

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  bootOverrides(ipc, { instances: [DTO] });
  // 任务挂着不返回：只看入队与发出的参数
  ipc.overrides.set("rollback_modpack", () => new Promise(() => undefined));
  onClose = vi.fn();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("回到上一版的确认弹窗", () => {
  it("上一版仍在平台上：写明来回两版与变旧的 Mod 数，不用勾选，确认后以 allowUnlisted: false 入队并关上", async () => {
    await mount();
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.body("6.5.0", "6.4.1"));
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.modsOlder(3));
    expect(textOf(dialog())).not.toContain(MODPACK_ROLLBACK_COPY.takenDownTitle("modrinth"));
    expect(ackBox()).toBeNull();
    expect(confirmButton().getAttribute("aria-disabled")).toBeNull();

    await click(confirmButton());
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: ID, backupId: BACKUP_ID, allowUnlisted: false })]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("找不到留下这份备份的更新记录时不写变旧的 Mod 数", async () => {
    await mount({ history: [] });
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.body("6.5.0", "6.4.1"));
    expect(textOf(dialog())).not.toContain(MODPACK_ROLLBACK_COPY.modsOlder(3));
  });

  it("上一版已不在版本列表中：出撤下提示，没勾不能确认，勾了以 allowUnlisted: true 入队", async () => {
    await mount({ versions: [CURRENT_ROW] });
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.takenDownTitle("modrinth"));
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.takenDownBody);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    await click(confirmButton());
    expect(callsOf(ipc, "rollback_modpack")).toEqual([]);

    const box = ackBox();
    if (box === null) throw new Error("没有「仍然回到此版本」");
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.takenDownAck);
    await click(box);
    expect(box.getAttribute("aria-checked")).toBe("true");
    expect(confirmButton().getAttribute("aria-disabled")).toBeNull();

    await click(confirmButton());
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: ID, backupId: BACKUP_ID, allowUnlisted: true })]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("连不上 Modrinth 确认不了：同样必须勾选，勾了以 allowUnlisted: true 入队", async () => {
    await mount({ versions: new IpcError("network", "无法连接 Modrinth", { network: "connect" }) });
    expect(textOf(dialog())).toContain(MODPACK_ROLLBACK_COPY.unknownListing("modrinth"));
    expect(textOf(dialog())).not.toContain(MODPACK_ROLLBACK_COPY.takenDownTitle("modrinth"));
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");

    const box = ackBox();
    if (box === null) throw new Error("没有「仍然回到此版本」");
    await click(box);
    await click(confirmButton());
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: ID, backupId: BACKUP_ID, allowUnlisted: true })]);
  });

  it("CurseForge 整合包的上一版已不在版本列表中：撤下提示写 CurseForge，不写 Modrinth", async () => {
    await mount({ inst: CURSEFORGE_INST, versions: [CURRENT_ROW] });
    expect(textOf(dialog())).toContain("上一版已不在 CurseForge 的版本列表中");
    expect(textOf(dialog())).not.toContain("Modrinth");
  });

  it("连不上 CurseForge 确认不了：提示写 CurseForge，不写 Modrinth", async () => {
    await mount({ inst: CURSEFORGE_INST, versions: new IpcError("network", "请求 api.curseforge.com 失败", { network: "connect" }) });
    expect(textOf(dialog())).toContain("无法连接 CurseForge，未能确认上一版是否仍在平台上。");
    expect(textOf(dialog())).not.toContain("Modrinth");
  });

  it("实例此刻不能回滚时确认键带原因禁用", async () => {
    await mount({ lock: MODPACK_CARD_COPY.pendingLock });
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    await click(confirmButton());
    expect(callsOf(ipc, "rollback_modpack")).toEqual([]);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("没有可回的上一版时写「暂无备份」，确认键禁用", async () => {
    await mount({ status: modpackSyncStatusDto({ rollback_target: null }) });
    expect(textOf(dialog())).toContain(MODPACK_CARD_COPY.backupsNone);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
  });
});
