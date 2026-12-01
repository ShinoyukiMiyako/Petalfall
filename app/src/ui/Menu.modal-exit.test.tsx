// @vitest-environment jsdom
// 从菜单打开的弹窗关上时，焦点当场还到菜单触发器上，弹窗还要播一百多毫秒的退场。这期间触发器上的回车与空格不打开菜单，
// 退场播完之后照常。退场途中的断言都在关上的那次提交之后同步做（act 里的事件同步提交，退场不可能已经播完）；
// 等退场播完按真实时间用 waitForFrames（见 test/dom.ts）。
import { act, useState, type ReactNode } from "react";
import { beforeEach, expect, it } from "vitest";
import { OverlayProvider, OverlayRoot } from "../shell/overlay";
import { keydown, press, render, stubResizeObserver, waitForFrames } from "../test/dom";
import { Button } from "./Button";
import { isModalExiting, Modal } from "./Modal";
import { MoreMenu } from "./MoreMenu";

beforeEach(() => {
  stubResizeObserver();
});

const trigger = () => {
  const el = document.querySelector<HTMLButtonElement>('[aria-haspopup="menu"]');
  if (el === null) throw new Error("没有菜单触发器");
  return el;
};
/** 退场动画期间旧菜单还在文档里，取未在退场的那一个。 */
const menu = () => document.querySelector<HTMLElement>(':not([data-exiting]) > [role="menu"]');
const highlighted = () => {
  const id = menu()?.getAttribute("aria-activedescendant");
  return id ? document.getElementById(id)?.textContent : null;
};
const layers = () => [...document.querySelectorAll<HTMLElement>("[data-sk-modal-layer]")];
const openLayers = () => layers().filter((el) => !el.hasAttribute("data-exiting"));

function mount(page: ReactNode) {
  render(
    <OverlayProvider>
      {page}
      <OverlayRoot />
    </OverlayProvider>,
  );
}

/** 「更多操作」里的「重命名」打开弹窗，弹窗底栏的「完成」关上它。 */
function MenuPage() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <MoreMenu
        items={[
          { label: "重命名", onSelect: () => setOpen(true) },
          { label: "打开实例文件夹", onSelect: () => undefined },
        ]}
      />
      <Modal
        open={open}
        onClose={() => setOpen(false)}
        title="重命名实例"
        footer={
          <Button data-autofocus="" onClick={() => setOpen(false)}>
            完成
          </Button>
        }
      >
        正文
      </Modal>
    </>
  );
}

/** 全程用键盘：回车打开菜单、回车选「重命名」、在弹窗的「完成」上回车关掉。返回时弹窗刚开始退场，焦点已回到触发器。 */
function openAndCloseFromMenu() {
  act(() => trigger().focus());
  press("Enter");
  expect(highlighted()).toBe("重命名");
  press("Enter");
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  expect(openLayers()).toHaveLength(1);
  expect(document.activeElement?.textContent).toBe("完成");
  press("Enter");
  expect(openLayers()).toHaveLength(0);
  expect(layers()).toHaveLength(1);
  expect(isModalExiting()).toBe(true);
  expect(document.activeElement).toBe(trigger());
}

it("从菜单打开的弹窗退场期间，触发器上的回车与空格都不打开菜单；退场播完后同样的键照常打开", async () => {
  mount(<MenuPage />);
  openAndCloseFromMenu();

  press("Enter");
  expect(menu()).toBeNull();
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  press(" ");
  expect(menu()).toBeNull();
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  // 两下都落在退场途中：弹窗层还在，焦点也没被挪走
  expect(isModalExiting()).toBe(true);
  expect(document.activeElement).toBe(trigger());

  await waitForFrames(() => expect(layers()).toHaveLength(0));
  expect(isModalExiting()).toBe(false);
  expect(document.activeElement).toBe(trigger());

  press("Enter");
  expect(trigger().getAttribute("aria-expanded")).toBe("true");
  expect(highlighted()).toBe("重命名");
  keydown(document.activeElement as Element, "Escape");
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(trigger());

  press(" ");
  expect(trigger().getAttribute("aria-expanded")).toBe("true");
  expect(highlighted()).toBe("重命名");
});

// 退场中的弹窗层带 inert，指针点击穿过它落在下面的页面上，点的就是触发器本身，不是冲着弹窗按的第二下
it("从菜单打开的弹窗退场期间，指针点击触发器照常打开菜单（不高亮）", () => {
  mount(<MenuPage />);
  openAndCloseFromMenu();

  act(() => {
    trigger().dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  });
  expect(isModalExiting()).toBe(true);
  expect(trigger().getAttribute("aria-expanded")).toBe("true");
  expect(menu()).toBeInstanceOf(HTMLElement);
  expect(highlighted()).toBeNull();
});

it("不是从菜单打开的弹窗：退场期间打开它的按钮照常接住回车与空格", () => {
  const clicks: string[] = [];
  function PlainPage() {
    const [open, setOpen] = useState(false);
    return (
      <>
        <Button
          onClick={() => {
            clicks.push("新建实例");
            setOpen(true);
          }}
        >
          新建实例
        </Button>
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
      </>
    );
  }
  mount(<PlainPage />);
  const opener = [...document.querySelectorAll("button")].find((b) => b.textContent === "新建实例");
  if (opener === undefined) throw new Error("没有「新建实例」按钮");
  act(() => opener.focus());
  press("Enter");
  expect(clicks).toEqual(["新建实例"]);

  for (const key of ["Enter", " "] as const) {
    expect(document.activeElement?.textContent).toBe("完成");
    press("Enter");
    expect(isModalExiting()).toBe(true);
    expect(document.activeElement).toBe(opener);
    press(key);
    expect(openLayers()).toHaveLength(1);
  }
  expect(clicks).toEqual(["新建实例", "新建实例", "新建实例"]);
});
