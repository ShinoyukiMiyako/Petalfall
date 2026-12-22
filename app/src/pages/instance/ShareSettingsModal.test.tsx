// @vitest-environment jsdom
// 将游戏设置应用到其他实例的弹窗：备份与共用设置的说明排在目标列表之前，底栏左侧写明还差什么、将覆盖几个实例。
import { MotionGlobalConfig } from "framer-motion";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import type { InstanceDto } from "../../ipc/instances";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider, useLauncherSelector } from "../../state/launcher";
import type { SettingsPart, SettingsTargetDto } from "../../state/queries/game-settings";
import { findInstance } from "../../state/selectors";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { SHARE_SETTINGS_COPY as COPY } from "./share-settings-copy";
import styles from "./share-settings.module.css";
import { ShareSettingsModal } from "./ShareSettingsModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const SOURCE = "樱花生存";
const ALL_PARTS: SettingsPart[] = ["keys", "video", "sound", "servers"];

let view: Rendered | undefined;

function Host({ lockReason }: { lockReason: string | undefined }) {
  const inst = useLauncherSelector((s) => findInstance(s, SOURCE));
  return inst === undefined ? null : <ShareSettingsModal inst={inst} lockReason={lockReason} onClose={() => undefined} />;
}

async function open(instances: InstanceDto[], { parts = ALL_PARTS, lockReason }: { parts?: SettingsPart[]; lockReason?: string } = {}) {
  bootOverrides(ipc, { instances, pins: [] });
  ipc.overrides.set("list_instances", () => instances);
  const targets = instances.filter((i) => i.id !== SOURCE).map((i): SettingsTargetDto => ({ id: i.id, keys: "same" }));
  ipc.overrides.set("game_settings_plan", () => ({ parts, servers_unreadable: false, targets }));
  view = render(
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            <Host lockReason={lockReason} />
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>,
  );
  await act(async () => {
    await settle(20);
    await vi.advanceTimersByTimeAsync(1000);
  });
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

/** 底栏左侧那行状态；没有这一行为 null。 */
function status(): string | null {
  const el = dialog().querySelector(`.${styles.status}`);
  return el === null ? null : el.textContent;
}

function toggle(label: string) {
  const box = [...dialog().querySelectorAll<HTMLElement>('[role="checkbox"]')].find((el) => el.getAttribute("aria-label") === label);
  if (box === undefined) throw new Error(`没有目标「${label}」`);
  act(() => box.click());
}

function paragraph(text: string): HTMLElement {
  const found = [...dialog().querySelectorAll("p")].find((p) => p.textContent === text);
  if (found === undefined) throw new Error(`弹窗里没有「${text}」`);
  return found;
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers();
  resetRecorder(ipc);
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  MotionGlobalConfig.skipAnimations = false;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("将游戏设置应用到其他实例", () => {
  it("备份说明与共用设置的连带影响写在目标列表之前", async () => {
    await open([instanceDto(SOURCE, { isolated: true }), instanceDto("甲", { isolated: false }), instanceDto("乙", { isolated: false })]);
    const row = dialog().querySelector('[role="checkbox"][aria-label="甲"]');
    if (row === null) throw new Error("没有目标「甲」");
    for (const text of [COPY.backupNote, COPY.sharedTargets]) {
      expect(paragraph(text).compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING, text).toBeTruthy();
    }
  });

  it("底栏写明请选择目标实例，选中后写将覆盖的个数，取消勾选后写回", async () => {
    await open([instanceDto(SOURCE, { isolated: true }), instanceDto("甲", { isolated: true }), instanceDto("乙", { isolated: true })]);
    expect(status()).toBe("请选择目标实例");
    toggle("甲");
    expect(status()).toBe("将覆盖 1 个实例");
    toggle("乙");
    expect(status()).toBe("将覆盖 2 个实例");
    toggle("甲");
    toggle("乙");
    expect(status()).toBe("请选择目标实例");
  });

  it("选中一个不隔离的目标时，共用这份设置的其余目标一并计入，隔离的目标只算自己", async () => {
    await open([
      instanceDto(SOURCE, { isolated: true }),
      instanceDto("隔离", { isolated: true }),
      instanceDto("共用甲", { isolated: false }),
      instanceDto("共用乙", { isolated: false }),
    ]);
    toggle("隔离");
    expect(status()).toBe("将覆盖 1 个实例");
    toggle("共用甲");
    expect(status()).toBe("将覆盖 3 个实例");
    toggle("共用乙");
    expect(status()).toBe("将覆盖 3 个实例");
  });

  it("来源不能应用时底栏写它的原因，选中目标后仍是这一句", async () => {
    await open([instanceDto(SOURCE, { isolated: true }), instanceDto("甲", { isolated: true })], { lockReason: "正在安装" });
    expect(status()).toBe("正在安装");
    toggle("甲");
    expect(status()).toBe("正在安装");
  });

  it("没有其他实例、来源没有设置时底栏不写请选择", async () => {
    await open([instanceDto(SOURCE, { isolated: true })]);
    expect(paragraph(COPY.noTargets)).toBeTruthy();
    expect(dialog().textContent).not.toContain(COPY.backupNote);
    expect(status()).toBeNull();
    view?.unmount();
    await open([instanceDto(SOURCE, { isolated: true }), instanceDto("甲", { isolated: true })], { parts: [] });
    expect(dialog().textContent).toContain(COPY.emptySource);
    expect(status()).toBeNull();
  });
});
