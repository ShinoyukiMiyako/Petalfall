// 译表覆盖：放开了译文的语言，每个简体中文源表（X.zh-CN.ts）都要有同名译表（X.en-US.ts、X.zh-TW.ts）；已有的译表不论
// 放没放开，都与源表逐层同形。类型已经挡住大部分，这里防的是译表用 as 绕过类型，以及整张表原样复制、漏翻。
import { describe, expect, it } from "vitest";
import { isTranslated } from "../domain/ui-language";
import { UI_LANGUAGES, type UiLanguage } from "../ipc/config";

type Module = Readonly<Record<string, unknown>>;

const SOURCES = import.meta.glob<Module>("../**/*.zh-CN.ts", { eager: true });
const TRANSLATIONS: Readonly<Record<Exclude<UiLanguage, "zh-CN">, Readonly<Record<string, Module>>>> = {
  "en-US": import.meta.glob<Module>("../**/*.en-US.ts", { eager: true }),
  "zh-TW": import.meta.glob<Module>("../**/*.zh-TW.ts", { eager: true }),
};
const TARGETS = UI_LANGUAGES.filter((language) => language !== "zh-CN");

/** 没有简体中文源表的译表：后端错误码的正文，简体中文界面照写后端原文。键齐不齐由 copy/backend-errors.test.ts 对着后端源码核对。 */
const WITHOUT_SOURCE: ReadonlySet<string> = new Set(["../copy/backend-errors.zh-CN.ts"]);

/** 译表有意不收源表参数的条目：参数是后端的中文原文，别的语言不照写，另给一句。 */
const DROPS_ARGUMENT = /backend-reasons\.[\w-]+\.ts\.FAILURE_COPY\.other$/;

const CHINESE = /[\u3400-\u9fff]/;

function kindOf(value: unknown): string {
  if (Array.isArray(value)) return "数组";
  return value === null ? "null" : typeof value;
}

/** 译表与源表对不上的地方，逐条写明位置；同形时为空。 */
function mismatches(source: unknown, translated: unknown, path: string): string[] {
  const kind = kindOf(source);
  if (kindOf(translated) !== kind) return [`${path}：源表是 ${kind}，译表是 ${kindOf(translated)}`];
  if (typeof source === "function") {
    const [want, got] = [source.length, (translated as typeof source).length];
    return want === got || (got === 0 && DROPS_ARGUMENT.test(path)) ? [] : [`${path}：源表的函数收 ${want} 个参数，译表收 ${got} 个`];
  }
  if (Array.isArray(source)) {
    const items = translated as readonly unknown[];
    if (items.length !== source.length) return [`${path}：源表有 ${source.length} 项，译表有 ${items.length} 项`];
    return source.flatMap((item, i) => mismatches(item, items[i], `${path}[${i}]`));
  }
  if (typeof source !== "object" || source === null) return [];
  const [from, to] = [source as Module, translated as Module];
  return [
    ...Object.keys(from).flatMap((key) => (Object.hasOwn(to, key) ? mismatches(from[key], to[key], `${path}.${key}`) : [`${path}.${key}：译表缺这一项`])),
    ...Object.keys(to).flatMap((key) => (Object.hasOwn(from, key) ? [] : [`${path}.${key}：源表没有这一项`])),
  ];
}

/** 表里含中文字符的字符串，逐条写明位置。函数要调用了才有文字，查不到。 */
function chineseLeaves(value: unknown, path: string): string[] {
  if (typeof value === "string") return CHINESE.test(value) ? [`${path}：${value}`] : [];
  if (typeof value !== "object" || value === null) return [];
  return Object.entries(value).flatMap(([key, child]) => chineseLeaves(child, `${path}.${key}`));
}

describe("译表", () => {
  it.each(TARGETS)("%s：每个译表都有同名的简体中文源表、逐层同形；译文放开之后每个源表都要有译表", (language) => {
    const tables = TRANSLATIONS[language];
    const problems: string[] = [];
    for (const [path, source] of Object.entries(SOURCES)) {
      const name = path.replace(/\.zh-CN\.ts$/, `.${language}.ts`);
      const table = tables[name];
      if (table !== undefined) problems.push(...mismatches({ ...source }, { ...table }, name));
      else if (isTranslated(language)) problems.push(`缺少 ${name}`);
    }
    for (const name of Object.keys(tables)) {
      const source = name.replace(new RegExp(`\\.${language}\\.ts$`), ".zh-CN.ts");
      if (SOURCES[source] === undefined && !WITHOUT_SOURCE.has(source)) problems.push(`${name} 没有对应的 ${source}`);
    }
    expect(problems).toEqual([]);
  });

  it("英文译表里没有中文字符", () => {
    expect(Object.entries(TRANSLATIONS["en-US"]).flatMap(([name, table]) => chineseLeaves({ ...table }, name))).toEqual([]);
  });
});

describe("比对规则", () => {
  const SOURCE = { TITLE: "主页", STEPS: ["一", "二"], count: (n: number) => `${n} 个`, CARD: { body: "正文" } };

  it("同形的译表没有出入", () => {
    expect(mismatches(SOURCE, { TITLE: "Home", STEPS: ["One", "Two"], count: (n: number) => `${n}`, CARD: { body: "Body" } }, "copy")).toEqual([]);
  });

  it("缺键、多键、类型不符、参数个数与项数不同都写明位置", () => {
    expect(mismatches(SOURCE, { TITLE: () => "Home", STEPS: ["One"], count: () => "", CARD: { heading: "Body" } }, "copy")).toEqual([
      "copy.TITLE：源表是 string，译表是 function",
      "copy.STEPS：源表有 2 项，译表有 1 项",
      "copy.count：源表的函数收 1 个参数，译表收 0 个",
      "copy.CARD.body：译表缺这一项",
      "copy.CARD.heading：源表没有这一项",
    ]);
  });

  it("英文表里原样留下的中文会被找出来", () => {
    expect(chineseLeaves({ TITLE: "Home", STEPS: ["One", "二"], CARD: { body: "正文" } }, "copy")).toEqual(["copy.STEPS.1：二", "copy.CARD.body：正文"]);
  });
});
