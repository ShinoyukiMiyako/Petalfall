// 菜单项右侧提示的宽度约定：jsdom 不做布局，这里直接读样式表核对声明。
import { describe, expect, it } from "vitest";
import { declarationOf, readCss } from "../test/contrast";

const css = readCss(new URL("./Menu.module.css", import.meta.url));

describe("菜单项右侧提示的最小宽度", () => {
  it("取 8ch 与提示自身宽度中小的那个：「当前」这类短提示只占自己的宽，长标签不被提早截断", () => {
    expect(declarationOf(css, ".hint", "min-width")).toBe("calc-size(max-content, min(size, 8ch))");
  });
});
