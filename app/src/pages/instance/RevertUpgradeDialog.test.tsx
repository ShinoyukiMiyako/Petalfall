// @vitest-environment jsdom
// 回滚升级的确认框：正文按升级记录写明版本、Mod 与存档备份，实例被锁时确认键不可按，确认后调后端并通知结果。
import { AnimatePresence, MotionGlobalConfig } from "framer-motion";
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ACTION_ERROR, TASK_TOAST } from "../../copy/flows";
import type { RevertOutcomeDto, UpgradeRecordDto } from "../../ipc/clone-upgrade";
import { IpcError } from "../../ipc/errors";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RevertUpgradeDialog } from "./RevertUpgradeDialog";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const NOW = Date.UTC(2026, 11, 2, 12);
const ID = "生存";

let view: Rendered | undefined;
let launcher: LauncherApi;
let closes: number;

function record(over: Partial<UpgradeRecordDto> = {}): UpgradeRecordDto {
  return {
    started_at: NOW - 60_000,
    from: { mc_version: "1.20.1", loader: "fabric", loader_version: "0.15.11", optifine: null },
    to: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
    stage: "done",
    migrated: 3,
    disabled: 2,
    world_backups: [],
    ...over,
  };
}

/** 头图的挂法：只在打开时挂上、关上时经 AnimatePresence 退场。 */
function Host({ dto, lockReason }: { dto: UpgradeRecordDto; lockReason: string | undefined }) {
  launcher = useLauncher();
  const [open, setOpen] = useState(true);
  const inst = launcher.state.instances.find((i) => i.id === ID);
  if (inst === undefined) return null;
  return (
    <AnimatePresence>
      {open && (
        <RevertUpgradeDialog
          key="revert"
          inst={inst}
          record={dto}
          lockReason={lockReason}
          onClose={() => {
            closes += 1;
            setOpen(false);
          }}
        />
      )}
    </AnimatePresence>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

async function open(dto: UpgradeRecordDto, lockReason?: string) {
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Host dto={dto} lockReason={lockReason} />
          <OverlayRoot />
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]');
  if (el === null) throw new Error("没有打开的确认框");
  return el;
}

/** 正文的各段（不含按钮与读屏补读区）。 */
function paragraphs(): (string | null)[] {
  return [...dialog().querySelectorAll("p")].map((p) => p.textContent);
}

function confirmKey(): HTMLButtonElement {
  const el = dialog().querySelector<HTMLButtonElement>('button[data-variant="danger"]');
  if (el === null) throw new Error("确认框里没有危险确认键");
  return el;
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  closes = 0;
  bootOverrides(ipc, { instances: [instanceDto(ID, { isolated: true, loaders: [{ kind: "fabric", version: "0.16.10" }] })] });
});

afterEach(() => {
  MotionGlobalConfig.skipAnimations = false;
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("回滚升级的确认框：正文", () => {
  it("升级已完成：标题点名实例，写明从目标版本回到升级前的版本、回滚与重新启用的 Mod 数，存档不随之回滚；没有备份时不提备份", async () => {
    await open(record());
    expect(dialog().querySelector("h2")?.textContent).toBe("回滚「生存」的升级？");
    expect(paragraphs()).toEqual([
      "游戏版本与加载器将从 1.21.1 · Fabric 0.16.10 恢复到 1.20.1 · Fabric 0.15.11。将回滚 3 个 Mod 的更新。将重新启用升级时停用的 2 个 Mod。",
      "存档不随之回滚。",
    ]);
    expect(dialog().querySelector("ul")).toBeNull();
    expect(confirmKey().textContent).toBe("回滚");
    expect(confirmKey().getAttribute("aria-disabled")).toBeNull();
  });

  it("就地升级前备份过存档：列出备份所属的存档名，并说明从存档备份里手动恢复", async () => {
    await open(
      record({
        migrated: 1,
        disabled: 0,
        world_backups: [
          { world: "新世界", file: "新世界-2026-12-02_11-59-00.zip" },
          { world: "旧世界", file: "旧世界-2026-12-02_11-59-01.zip" },
        ],
      }),
    );
    expect(paragraphs()).toEqual([
      "游戏版本与加载器将从 1.21.1 · Fabric 0.16.10 恢复到 1.20.1 · Fabric 0.15.11。将回滚 1 个 Mod 的更新。",
      "存档不随之回滚。",
      "升级前已备份以下存档：",
      "如需恢复，请在存档备份中手动选择升级前的备份。",
    ]);
    expect([...dialog().querySelectorAll("ul li")].map((li) => li.textContent)).toEqual(["新世界", "旧世界"]);
  });

  it("上次升级未完成：只说未完成、回到升级前；目标没指定加载器版本时只写加载器名，原版只写游戏版本", async () => {
    await open(
      record({
        stage: "installing",
        from: { mc_version: "1.20.1", loader: null, loader_version: null, optifine: null },
        to: { mc_version: "1.21.1", loader: "quilt", loader_version: null, optifine: null },
        migrated: 0,
        disabled: 0,
      }),
    );
    expect(paragraphs()).toEqual(["上次升级到 1.21.1 · Quilt 未完成。回滚将恢复到升级前的 1.20.1。", "存档不随之回滚。"]);
  });
});

describe("回滚升级的确认框：确认", () => {
  it("实例被锁：原因写进正文，确认键不可按，点了不调后端", async () => {
    const reason = "游戏正在运行，结束后才能升级";
    await open(record(), reason);
    expect(dialog().textContent).toContain(reason);
    expect(confirmKey().getAttribute("aria-disabled")).toBe("true");
    act(() => confirmKey().click());
    await flush();
    expect(callsOf(ipc, "revert_instance_upgrade")).toEqual([]);
    expect(closes).toBe(0);
  });

  it("确认：关框、按实例 id 调后端回滚，做完重扫实例并发出完成通知", async () => {
    const outcome: RevertOutcomeDto = { id: ID, rolled_back: 3, removed: ["fabric-api-0.92.jar"], enabled: ["sodium.jar", "lithium.jar"] };
    ipc.overrides.set("revert_instance_upgrade", () => outcome);
    await open(record());
    const scans = callsOf(ipc, "list_instances").length;
    act(() => confirmKey().click());
    await flush();
    expect(closes).toBe(1);
    expect(document.querySelector('[data-sk-modal-layer]:not([data-exiting]) [role="dialog"]')).toBeNull();
    expect(callsOf(ipc, "revert_instance_upgrade")).toEqual([{ id: ID }]);
    expect(callsOf(ipc, "list_instances").length).toBe(scans + 1);
    const done = TASK_TOAST.reverted(ID);
    expect(launcher.state.toasts.map((t) => [t.tone, t.title, t.body])).toContainEqual(["success", done.title, done.body]);
  });

  it("回滚已做完、随后重扫实例失败：照样发完成通知，重扫的失败按刷新实例列表另报，不说成无法回滚", async () => {
    ipc.overrides.set("revert_instance_upgrade", (): RevertOutcomeDto => ({ id: ID, rolled_back: 3, removed: [], enabled: [] }));
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await open(record());
    ipc.overrides.set("list_instances", () => {
      throw new IpcError("io", "网络位置不可用");
    });
    act(() => confirmKey().click());
    await flush();
    expect(callsOf(ipc, "revert_instance_upgrade")).toEqual([{ id: ID }]);
    const toasts = launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);
    const done = TASK_TOAST.reverted(ID);
    expect(toasts).toContainEqual(["success", done.title, done.body]);
    expect(toasts).toContainEqual(["error", ACTION_ERROR.refreshInstances, "网络位置不可用"]);
    expect(toasts.map(([, title]) => title)).not.toContain(ACTION_ERROR.revertUpgrade);
  });

  it("后端拒绝：经统一错误处理报「无法回滚升级」与后端原文，不发完成通知", async () => {
    const message = "无法回滚实例「生存」的升级：升级之后游戏版本或加载器已改动，无法回滚";
    ipc.overrides.set("revert_instance_upgrade", () => {
      throw new IpcError("upgrade_not_revertible", message, { id: ID, reason: "升级之后游戏版本或加载器已改动，无法回滚" });
    });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    await open(record());
    act(() => confirmKey().click());
    await flush();
    expect(callsOf(ipc, "revert_instance_upgrade")).toEqual([{ id: ID }]);
    const toasts = launcher.state.toasts.map((t) => [t.tone, t.title, t.body]);
    expect(toasts).toContainEqual(["error", ACTION_ERROR.revertUpgrade, message]);
    expect(toasts.map(([, title]) => title)).not.toContain(TASK_TOAST.reverted(ID).title);
  });
});
