// @vitest-environment jsdom
// 改用整合包的配置：列出可改用的配置，一个都没勾时确认键带原因禁用，勾了的以 paths 入队并关上；实例占着时同样禁用。
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { instanceFromDto } from "../../../domain/adapt";
import type { InstanceDto } from "../../../ipc/instances";
import { OverlayProvider, OverlayRoot } from "../../../shell/overlay";
import { LauncherProvider } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { modpackSyncStatusDto } from "../../../test/modpack-update";
import { AdoptModal } from "./AdoptModal";
import { MODPACK_ADOPT_COPY, MODPACK_CARD_COPY } from "./copy";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "Fabulously Optimized";
const DTO: InstanceDto = instanceDto(ID, {
  loaders: [{ kind: "fabric", version: "0.16.10" }],
  modpack: { platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-650", name: "Fabulously Optimized", version: "6.5.0" },
});
const INST = instanceFromDto(DTO, { pins: [], busyTaskInstanceIds: new Set() });
const V650 = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T00:00:00Z" };
const FILES = ["config/iris.properties", "config/sodium-options.json"];

let onClose: Mock<() => void>;

function Harness({ lock }: { lock?: string }) {
  const [open, setOpen] = useState(true);
  return (
    <AdoptModal
      open={open}
      inst={INST}
      queryId={ID}
      packName="Fabulously Optimized"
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

async function mount({ files = FILES, lock }: { files?: string[]; lock?: string } = {}) {
  ipc.overrides.set("modpack_sync_status", () => modpackSyncStatusDto({ current: V650 }));
  ipc.overrides.set("modpack_adoptable_files", () => files);
  render(
    <LauncherProvider>
      <OverlayProvider>
        <Harness lock={lock} />
        <OverlayRoot />
      </OverlayProvider>
    </LauncherProvider>,
  );
  await flush();
}

function dialog(): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((d) => d.closest("[inert]") === null);
  if (found === undefined) throw new Error("改用确认弹窗没有打开");
  return found;
}

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function confirmButton(): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>("button")].find((b) => textOf(b) === MODPACK_ADOPT_COPY.confirm);
  if (found === undefined) throw new Error("没有「改用」按钮");
  return found;
}

/** 可见标签写在复选框里，逐行的复选框只有读屏名。 */
function box(label: string): HTMLButtonElement {
  const found = [...dialog().querySelectorAll<HTMLButtonElement>('button[role="checkbox"]')].find((b) => b.getAttribute("aria-label") === label || textOf(b) === label);
  if (found === undefined) throw new Error(`没有复选框 ${label}`);
  return found;
}

async function click(el: HTMLElement) {
  act(() => el.click());
  await flush();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  bootOverrides(ipc, { instances: [DTO] });
  // 任务挂着不返回：只看入队与发出的参数
  ipc.overrides.set("adopt_modpack_files", () => new Promise(() => undefined));
  onClose = vi.fn();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("改用整合包的配置", () => {
  it("列出可改用的配置；一个都没勾时确认键带原因禁用", async () => {
    await mount();
    expect(textOf(dialog())).toContain(MODPACK_ADOPT_COPY.body("6.5.0"));
    for (const path of FILES) expect(textOf(dialog())).toContain(path);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    await click(confirmButton());
    expect(callsOf(ipc, "adopt_modpack_files")).toEqual([]);
  });

  it("勾了的以 paths 入队并关上", async () => {
    await mount();
    await click(box(MODPACK_ADOPT_COPY.one("config/sodium-options.json")));
    expect(confirmButton().getAttribute("aria-disabled")).toBeNull();
    await click(confirmButton());
    expect(callsOf(ipc, "adopt_modpack_files")).toEqual([expect.objectContaining({ id: ID, paths: ["config/sodium-options.json"] })]);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("「全部改用整合包的版本」勾上全部", async () => {
    await mount();
    await click(box(MODPACK_ADOPT_COPY.all));
    await click(confirmButton());
    expect(callsOf(ipc, "adopt_modpack_files")).toEqual([expect.objectContaining({ id: ID, paths: FILES })]);
  });

  it("实例此刻不能改动时确认键带原因禁用", async () => {
    await mount({ lock: MODPACK_CARD_COPY.pendingLock });
    await click(box(MODPACK_ADOPT_COPY.all));
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
    await click(confirmButton());
    expect(callsOf(ipc, "adopt_modpack_files")).toEqual([]);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("清单已空时说明没有可改用的配置", async () => {
    await mount({ files: [] });
    expect(textOf(dialog())).toContain(MODPACK_ADOPT_COPY.empty);
    expect(confirmButton().getAttribute("aria-disabled")).toBe("true");
  });
});
