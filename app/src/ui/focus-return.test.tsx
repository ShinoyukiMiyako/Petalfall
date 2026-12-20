// @vitest-environment jsdom
import { act, StrictMode, useLayoutEffect, useRef, useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { OverlayProvider, OverlayRoot } from "../shell/overlay";
import { render, type Rendered } from "../test/dom";
import { FocusReturnPoint } from "./focus-return";
import { Modal } from "./Modal";

let view: Rendered | undefined;

afterEach(() => {
  view?.unmount();
  view = undefined;
});

const byText = (text: string) => [...document.querySelectorAll("button")].find((b) => b.textContent === text) as HTMLButtonElement;

describe("焦点归还", () => {
  // 导入确认步：说明块开始退场（Appear 的退场层带 inert），打开清单的按钮还在文档里。
  // 浏览器里焦点还给它会落空、掉回 body；jsdom 不实现 inert，焦点会落在它身上
  it("原焦点元素还在文档里、但在 inert 子树里：落到它所在区域里第一个接得住焦点的控件", () => {
    const handles: { open?: () => void; close?: () => void } = {};
    function Host() {
      const [open, setOpen] = useState(false);
      const [leaving, setLeaving] = useState(false);
      handles.open = () => {
        setOpen(true);
        setLeaving(true);
      };
      handles.close = () => setOpen(false);
      return (
        <div>
          <div inert={leaving}>
            <button>查看这些文件</button>
          </div>
          <button>继续导入</button>
          <FocusReturnPoint active={open} />
          {open && <button>清单</button>}
        </div>
      );
    }
    view = render(<Host />);
    act(() => byText("查看这些文件").focus());
    act(() => handles.open?.());
    act(() => byText("清单").focus());
    act(() => handles.close?.());
    // 关上那一刻说明块还在退场：打开前记下的按钮仍在 inert 子树里
    expect(byText("查看这些文件").closest("[inert]")).not.toBeNull();
    expect(document.activeElement).toBe(byText("继续导入"));
  });

  // 确认框叠在弹窗上，确认后整个流程关掉：底层弹窗整层带 inert 开始退场，它的归还点先把焦点还给页面上打开它的按钮。
  // 确认框记下的是底层底栏的按钮，在 inert 层里接不住；不能退到底层弹窗本身（浏览器拒绝聚焦，jsdom 会聚焦上去），
  // 也不能退到内容区，那会把焦点从页面按钮上抢走
  it("原焦点元素与它所在的整个弹窗都在退场：不动焦点，留给底层弹窗的归还", () => {
    const handles: { open?: () => void; closeAll?: () => void } = {};
    function Host() {
      const [confirm, setConfirm] = useState(false);
      const [leaving, setLeaving] = useState(false);
      handles.open = () => setConfirm(true);
      handles.closeAll = () => {
        byText("打开流程").focus();
        setLeaving(true);
        setConfirm(false);
      };
      return (
        <div>
          <button>打开流程</button>
          <div role="dialog" tabIndex={-1} inert={leaving}>
            <button>下一步</button>
          </div>
          <FocusReturnPoint active={confirm} />
          {confirm && <button>确认</button>}
        </div>
      );
    }
    view = render(<Host />);
    act(() => byText("下一步").focus());
    act(() => handles.open?.());
    act(() => byText("确认").focus());
    act(() => handles.closeAll?.());
    expect(byText("下一步").closest("[inert]")).not.toBeNull();
    expect(document.activeElement).toBe(byText("打开流程"));
  });

  it("原焦点元素可用：照常还给它", () => {
    const handles: { open?: () => void; close?: () => void } = {};
    function Host() {
      const [open, setOpen] = useState(false);
      handles.open = () => setOpen(true);
      handles.close = () => setOpen(false);
      return (
        <div>
          <button>查看这些文件</button>
          <button>继续导入</button>
          <FocusReturnPoint active={open} />
          {open && <button>清单</button>}
        </div>
      );
    }
    view = render(<Host />);
    act(() => byText("查看这些文件").focus());
    act(() => handles.open?.());
    act(() => byText("清单").focus());
    act(() => handles.close?.());
    expect(document.activeElement).toBe(byText("查看这些文件"));
  });

  it.each([
    { name: "还给触发按钮", moveFocus: false },
    { name: "保留主动移到别处的焦点", moveFocus: true },
  ])("直接卸载开着的 Modal：$name", async ({ moveFocus }) => {
    function Host({ show }: { show: boolean }) {
      return (
        <OverlayProvider>
          <button>打开弹窗</button>
          <button>其他操作</button>
          {show && <Modal open title="详情" onClose={() => undefined} motionMode="fade" />}
          <OverlayRoot />
        </OverlayProvider>
      );
    }

    view = render(<Host show={false} />);
    const opener = byText("打开弹窗");
    const other = byText("其他操作");
    act(() => opener.focus());
    view.rerender(<Host show />);
    expect(document.activeElement?.getAttribute("role")).toBe("dialog");

    view.rerender(<Host show={false} />);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    if (moveFocus) act(() => other.focus());
    await Promise.resolve();

    expect(document.activeElement).toBe(moveFocus ? other : opener);
  });

  // 开发构建的 StrictMode 在新挂载后把 effect 拆掉再重跑。拆的那一步当作关闭去归还的话，焦点先跳回打开前的元素，
  // 再被浮层抢回来；叠着焦点圈定时会被拉到头部的「关闭」，重跑时又把它记成打开前的焦点
  it("StrictMode 重跑 effect 不算关闭：焦点不离开浮层；真正卸载时照常还给打开前的元素", async () => {
    const handles: { open?: () => void; close?: () => void } = {};
    function Panel() {
      const ref = useRef<HTMLButtonElement>(null);
      useLayoutEffect(() => ref.current?.focus(), []);
      return (
        <>
          <FocusReturnPoint active />
          <button ref={ref}>清单</button>
        </>
      );
    }
    function Host() {
      const [open, setOpen] = useState(false);
      handles.open = () => setOpen(true);
      handles.close = () => setOpen(false);
      return (
        <div>
          <button>查看全部</button>
          {open && <Panel />}
        </div>
      );
    }
    view = render(
      <StrictMode>
        <Host />
      </StrictMode>,
    );
    const opener = byText("查看全部");
    act(() => opener.focus());
    const focused: string[] = [];
    const record = (event: FocusEvent) => focused.push((event.target as HTMLElement).textContent ?? "");
    document.addEventListener("focusin", record);
    act(() => handles.open?.());
    await Promise.resolve();
    const list = byText("清单");
    const whileOpen = document.activeElement;
    act(() => handles.close?.());
    await Promise.resolve();
    document.removeEventListener("focusin", record);
    expect(whileOpen).toBe(list);
    expect(focused).toEqual(["清单", "查看全部"]);
    expect(document.activeElement).toBe(opener);
  });
});
