// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { MotionConfig } from "framer-motion";
import { act, useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { faceSwap } from "../lib/motion";
import { OverlayProvider, OverlayRoot } from "../shell/overlay";
import { render, type Rendered } from "../test/dom";
import { Checkbox, type CheckState } from "./Checkbox";
import styles from "./Checkbox.module.css";

let view: Rendered | undefined;

afterEach(() => {
  view?.unmount();
  view = undefined;
});

function Host({ initial }: { initial: CheckState }) {
  const [state, set] = useState<CheckState>(initial);
  return <Checkbox checked={state} label="全选" onChange={set} />;
}

describe("Checkbox 换勾号与减少动画", () => {
  it.each([
    ["never", `scale(${faceSwap.pop.initial.scale})`],
    ["always", ""],
  ] as const)("新勾号平常从略小处弹出；减少动画（%s）时只淡入、入场起点不带缩放，旧短横照旧留在原处淡出", (reducedMotion, transform) => {
    view = render(
      <OverlayProvider>
        <MotionConfig reducedMotion={reducedMotion}>
          <Host initial="mixed" />
        </MotionConfig>
        <OverlayRoot />
      </OverlayProvider>,
    );
    const box = document.querySelector('[role="checkbox"]') as HTMLButtonElement;
    const glyphs = () => [...box.querySelectorAll<HTMLElement>(`.${styles.glyph}`)];
    const [minus] = glyphs();

    act(() => box.click());
    const [leaving, entering] = glyphs();
    expect(leaving).toBe(minus);
    expect(entering.querySelector("svg")).not.toBeNull();
    expect(entering.style.opacity).toBe("0");
    expect(entering.style.transform).toBe(transform);
  });
});

// jsdom 不做布局：方框对齐哪一行只能读样式表核对。jsdom 环境里的 URL 是 jsdom 自己的实现，node:fs 不认，按文件路径读
const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "Checkbox.module.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** 选择器恰好为 selector 的那条规则的声明体。 */
function ruleOf(selector: string): string {
  const at = css.indexOf(`\n${selector} {`);
  if (at < 0) throw new Error(`样式里缺少 ${selector}`);
  return css.slice(at + selector.length + 3, css.indexOf("}", at));
}

describe("Checkbox 带说明", () => {
  it("说明排在标签下面、与标签同属一个复选框，点说明同样切换；只有带说明的方框改为对齐标签的第一行", () => {
    const changes: boolean[] = [];
    view = render(
      <OverlayProvider>
        <Checkbox checked={false} label="在副本上升级" description="原实例保持不变" onChange={(next) => changes.push(next)} />
        <Checkbox checked={false} label="显示快照" onChange={() => undefined} />
        <OverlayRoot />
      </OverlayProvider>,
    );
    const [described, plain] = [...document.querySelectorAll<HTMLButtonElement>('[role="checkbox"]')];
    const text = described.querySelector(`.${styles.text}`);
    if (text === null) throw new Error("带说明的复选框没有文字列");
    expect([...text.children].map((child) => [child.className, child.textContent])).toEqual([
      [styles.label, "在副本上升级"],
      [styles.description, "原实例保持不变"],
    ]);
    act(() => (text.lastElementChild as HTMLElement).click());
    expect(changes).toEqual([true]);
    expect(described.dataset.described).toBe("true");

    expect(plain.dataset.described).toBeUndefined();
    expect(plain.querySelector(`.${styles.text}`)).toBeNull();
    expect(plain.querySelector(`.${styles.label}`)?.textContent).toBe("显示快照");

    expect(ruleOf(".root")).toContain("align-items: center;");
    expect(ruleOf(".root[data-described]")).toContain("align-items: flex-start;");
    expect(ruleOf(".root[data-described] .box")).toContain("margin-top: 3px;");
    expect(ruleOf(".text")).toContain("padding-top: 1px;");
    expect(ruleOf(".description")).toContain("color: var(--sk-text-2);");
  });
});
