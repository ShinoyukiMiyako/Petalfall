// @vitest-environment jsdom
// @module-tag heavy-page
// 焦点停在账户胶囊上时按快捷键打开的弹窗关上，焦点当场还回胶囊，弹窗还要播一百多毫秒的退场。这期间胶囊上的回车与空格
// 不打开账户菜单，指针点击照常，退场播完之后键盘也照常。退场途中的断言都在关上的那次提交之后同步做；
// 等退场播完按真实时间用 waitForFrames（见 test/dom.ts），整个文件不换假定时器。
import { act, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { stubCanvas } from "../art/illustrations/test-canvas";
import { LauncherProvider } from "../state/launcher";
import { press, render, stubMatchMedia, stubResizeObserver, waitForFrames, type Rendered } from "../test/dom";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, resetRecorder } from "../test/launcher";
import { Button } from "../ui/Button";
import { isModalExiting, Modal } from "../ui/Modal";
import { AccountCapsule } from "./AccountCapsule";
import { OverlayRoot } from "./overlay";
import { ShellProvider } from "./shell";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

let view: Rendered | undefined;
let setModalOpen: (open: boolean) => void;

/** 由测试控制开合的弹窗，代替快捷键打开的那一个（打开时焦点在哪，关上时就还到哪）；底栏的「完成」关上它。 */
function ShortcutModal() {
  const [open, setOpen] = useState(false);
  setModalOpen = setOpen;
  return (
    <Modal
      open={open}
      onClose={() => setOpen(false)}
      title="新建实例"
      footer={
        <Button data-autofocus="" onClick={() => setOpen(false)}>
          完成
        </Button>
      }
    >
      正文
    </Modal>
  );
}

/** 真实时间下让挂起的命令与回调跑完。 */
const flush = () =>
  act(async () => {
    for (let i = 0; i < 10; i++) await new Promise<void>((resolve) => setTimeout(resolve, 0));
  });

async function mount() {
  view = render(
    <LauncherProvider>
      <ShellProvider>
        <AccountCapsule />
        <ShortcutModal />
        <OverlayRoot />
      </ShellProvider>
    </LauncherProvider>,
  );
  await flush();
}

const capsule = () => {
  const el = view?.container.querySelector<HTMLButtonElement>("button[data-kind]");
  if (el === null || el === undefined) throw new Error("找不到账户胶囊");
  return el;
};
/** 关着的菜单在退场途中还留在文档里，取未在退场的那一个。 */
const menu = () => document.querySelector<HTMLElement>(':not([data-exiting]) > [role="menu"]');
const layers = () => [...document.querySelectorAll<HTMLElement>("[data-sk-modal-layer]")];
const openLayers = () => layers().filter((el) => !el.hasAttribute("data-exiting"));

/** 焦点放在胶囊上打开弹窗，在弹窗的「完成」上回车关掉。返回时弹窗刚开始退场，焦点已回到胶囊。 */
function openAndCloseModalFromCapsule() {
  expect(capsule().dataset.kind).toBe("account");
  act(() => capsule().focus());
  act(() => setModalOpen(true));
  expect(openLayers()).toHaveLength(1);
  expect(document.activeElement?.textContent).toBe("完成");
  press("Enter");
  expect(openLayers()).toHaveLength(0);
  expect(layers()).toHaveLength(1);
  expect(isModalExiting()).toBe(true);
  expect(document.activeElement).toBe(capsule());
}

beforeEach(() => {
  resetRecorder(ipc);
  stubResizeObserver();
  stubMatchMedia(false);
  stubCanvas();
  bootOverrides(ipc, { accounts: [accountDto()] });
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
  ipc.overrides.set("skin_info", () => null);
});
afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.unstubAllGlobals();
});

it("弹窗退场期间，胶囊上的回车与空格都不打开账户菜单；退场播完后回车照常打开", async () => {
  await mount();
  openAndCloseModalFromCapsule();

  press("Enter");
  expect(capsule().getAttribute("aria-expanded")).toBe("false");
  expect(menu()).toBeNull();
  press(" ");
  expect(capsule().getAttribute("aria-expanded")).toBe("false");
  expect(menu()).toBeNull();
  // 两下都落在退场途中：弹窗层还在，焦点也没被挪走
  expect(isModalExiting()).toBe(true);
  expect(document.activeElement).toBe(capsule());

  await waitForFrames(() => expect(layers()).toHaveLength(0));
  expect(isModalExiting()).toBe(false);
  expect(document.activeElement).toBe(capsule());

  press("Enter");
  expect(capsule().getAttribute("aria-expanded")).toBe("true");
  expect(menu()).toBeInstanceOf(HTMLElement);
});

// 退场中的弹窗层带 inert，指针点击穿过它落在下面的页面上，点的就是胶囊本身，不是冲着弹窗按的第二下
it("弹窗退场期间，指针点击胶囊照常打开账户菜单", async () => {
  await mount();
  openAndCloseModalFromCapsule();

  act(() => {
    capsule().dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
  expect(isModalExiting()).toBe(true);
  expect(capsule().getAttribute("aria-expanded")).toBe("true");
  expect(menu()).toBeInstanceOf(HTMLElement);
});
