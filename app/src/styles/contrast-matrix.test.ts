// 令牌级对比度矩阵：六种明暗与强调色组合，各在普通令牌与性能模式令牌（再叠上 :root[data-sk-lite]）下核对几组基础配对。
// 组件里具体叠在什么底上由各自的对比度测试管，这里只防令牌本身的取值回退。
import { describe, expect, it } from "vitest";
import { APPEARANCES, contrast, declarationsOf, readCss, resolveColor, tokensOf, type AppearanceName, type Rgb } from "../test/contrast";

const tokensCss = readCss(new URL("./tokens.css", import.meta.url));
const LITE = declarationsOf(tokensCss, ":root[data-sk-lite]");
const BLACK: Rgb = [0, 0, 0];
const APPEARANCE_NAMES = Object.keys(APPEARANCES) as AppearanceName[];
const STATUSES = ["ok", "warn", "danger", "info"] as const;

type Tokens = Map<string, string>;

/** 两套令牌：性能模式块写在全文最后，覆盖在当前明暗与强调色合并出的令牌上。 */
const VARIANTS: [string, (tokens: Tokens) => Tokens][] = [
  ["普通", (tokens) => tokens],
  ["性能模式", (tokens) => new Map([...tokens, ...LITE])],
];

interface Pair {
  fg: string;
  ground: string;
  min: number;
}

// text-3 是占位与禁用色，刻意比正文浅，用来表示「尚未填写」或「不可用」，不按可读正文的 4.5:1 要求，所以不进矩阵。
const PAIRS: Pair[] = [
  ...["text", "text-2"].flatMap((fg) => ["bg", "bg-2", "bg-3", "surface", "card"].map((ground) => ({ fg, ground, min: 4.5 }))),
  ...["accent", "accent-strong"].flatMap((fg) => ["surface", "bg"].map((ground) => ({ fg, ground, min: 4.5 }))),
  { fg: "accent-ink", ground: "accent", min: 4.5 },
  ...STATUSES.map((status) => ({ fg: `${status}-ink`, ground: status, min: 4.5 })),
  ...STATUSES.flatMap((status) => [`${status}-tint`, "surface"].map((ground) => ({ fg: status, ground, min: 4.5 }))),
  { fg: "line-strong", ground: "surface", min: 3 },
];

const color = (tokens: Tokens, name: string, backdrop: Rgb) => resolveColor(`var(--sk-${name})`, tokens, backdrop);

/** 不达标的配对，写成「前景 / 底 实际值 < 下限」。半透明的底（卡片底）先叠到窗口底色 bg 上。 */
function shortfalls(tokens: Tokens): string[] {
  const windowGround = color(tokens, "bg", BLACK);
  return PAIRS.flatMap(({ fg, ground, min }) => {
    const under = color(tokens, ground, windowGround);
    const ratio = contrast(color(tokens, fg, under), under);
    return ratio >= min ? [] : [`${fg} / ${ground} ${ratio.toFixed(2)} < ${min}`];
  });
}

describe.each(VARIANTS)("%s令牌", (_variant, apply) => {
  it.each(APPEARANCE_NAMES)("%s：正文、强调色、实心底上的字、状态色与强描边全部达标", (appearance) => {
    expect(shortfalls(apply(tokensOf(appearance)))).toEqual([]);
  });
});

// 图标底座、备注框、只读框只靠 bg-2 与卡面分出层次，没有描边：两者太近时底就看不见，框里的文字像没对齐。
describe("凹陷底的层次", () => {
  it.each(APPEARANCE_NAMES)("%s：bg-2 与卡面至少拉开 1.14，bg-3 比 bg-2 再远一档", (appearance) => {
    const tokens = tokensOf(appearance);
    const windowGround = color(tokens, "bg", BLACK);
    const card = color(tokens, "card", windowGround);
    const [near, far] = ["bg-2", "bg-3"].map((ground) => contrast(color(tokens, ground, card), card));
    expect(Number(near.toFixed(2))).toBeGreaterThanOrEqual(1.14);
    expect(far / near).toBeGreaterThan(1.07);
  });

  it.each(APPEARANCE_NAMES.filter((name) => name.startsWith("夜樱")))("%s：状态色的字落在 bg-2 上的同色淡底里也不低于 4.5:1", (appearance) => {
    const tokens = tokensOf(appearance);
    const recess = color(tokens, "bg-2", BLACK);
    const failing = STATUSES.map((status) => {
      const under = color(tokens, `${status}-soft`, recess);
      return { status, ratio: Number(contrast(color(tokens, status, under), under).toFixed(2)) };
    }).filter((r) => r.ratio < 4.5);
    expect(failing).toEqual([]);
  });
});
