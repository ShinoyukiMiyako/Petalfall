// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { IpcError } from "../../../ipc/errors";
import type { VersionLinkDto } from "../../../ipc/pack-gate";
import { OverlayRoot } from "../../../shell/overlay";
import { ShellProvider } from "../../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../../state/appearance";
import { LauncherProvider, useLauncher, type LauncherApi } from "../../../state/launcher";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../../test/dom";
import type { IpcRecorder } from "../../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, settle } from "../../../test/launcher";
import { CopyVersionLink } from "./CopyVersionLink";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../../ipc/bridge", async (orig) => (await import("../../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "FO 生存";

let view: Rendered | undefined;
let launcher: LauncherApi;
let writeText: ReturnType<typeof vi.fn>;

function Probe() {
  launcher = useLauncher();
  return null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <Probe />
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

async function mount(props: { disabled?: boolean; disabledReason?: string } = {}) {
  view = render(
    <Providers>
      <CopyVersionLink instanceId={ID} disabled={props.disabled} disabledReason={props.disabledReason} />
    </Providers>,
  );
  await flush();
}

function copyButton(): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>("button");
  if (el === null) throw new Error("找不到复制版本链接按钮");
  return el;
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
  writeText = vi.fn(async (_text: string) => undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  bootOverrides(ipc, { instances: [instanceDto(ID, { isolated: true })], config: configDto() });
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("CopyVersionLink", () => {
  it("带包哈希时写入剪贴板并弹出成功通知", async () => {
    const dto: VersionLinkDto = {
      url: "https://modrinth.com/modpack/1KVo5zza/version/fo-641#petalfall-pack=0123456789abcdef0123456789abcdef",
      hashed: true,
    };
    ipc.overrides.set("pack_version_link", () => dto);
    await mount();

    expect(copyButton().textContent).toBe(AUTO_FOLLOW_COPY.copyVersionLink);
    await click(copyButton());

    expect(callsOf(ipc, "pack_version_link")).toEqual([{ id: ID }]);
    expect(writeText).toHaveBeenCalledWith(dto.url);
    expect(launcher.state.toasts).toContainEqual(expect.objectContaining({ tone: "success", title: AUTO_FOLLOW_COPY.copiedLink }));
  });

  it("hashed 为假时写入剪贴板并说明链接不带校验", async () => {
    const dto: VersionLinkDto = {
      url: "https://modrinth.com/modpack/1KVo5zza/version/fo-641",
      hashed: false,
    };
    ipc.overrides.set("pack_version_link", () => dto);
    await mount();

    await click(copyButton());

    expect(writeText).toHaveBeenCalledWith(dto.url);
    expect(launcher.state.toasts).toContainEqual(expect.objectContaining({ tone: "info", title: AUTO_FOLLOW_COPY.copiedLinkNoHash }));
  });

  it("生成链接失败时报错误通知且不写剪贴板", async () => {
    ipc.overrides.set("pack_version_link", () => {
      throw new IpcError("modpack_sync_not_platform", "此实例不是平台整合包");
    });
    await mount();

    await click(copyButton());

    expect(writeText).not.toHaveBeenCalled();
    expect(launcher.state.toasts).toContainEqual(
      expect.objectContaining({ tone: "error", title: AUTO_FOLLOW_COPY.copyLinkFailed, body: "此实例不是平台整合包" }),
    );
  });

  it("写剪贴板失败时不弹出已复制通知", async () => {
    ipc.overrides.set("pack_version_link", (): VersionLinkDto => ({
      url: "https://modrinth.com/modpack/1KVo5zza/version/fo-641",
      hashed: true,
    }));
    writeText.mockRejectedValueOnce(new Error("剪贴板不可用"));
    await mount();

    await click(copyButton());

    expect(launcher.state.toasts.some((t) => t.title === AUTO_FOLLOW_COPY.copiedLink || t.title === AUTO_FOLLOW_COPY.copiedLinkNoHash)).toBe(false);
    expect(launcher.state.toasts.some((t) => t.tone === "error")).toBe(true);
  });

  it("带禁用原因时不触发命令", async () => {
    await mount({ disabledReason: "尚未确定当前版本" });
    await click(copyButton());
    expect(callsOf(ipc, "pack_version_link")).toEqual([]);
    expect(writeText).not.toHaveBeenCalled();
  });
});
