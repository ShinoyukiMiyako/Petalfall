// 界面语言运行期：一次运行只用一种语言，入口在加载任何文案之前定下，之后不变；换语言要重新加载界面（state/ui-reload）。
// 文案模块求值时按它选表，所以定下之前求值文案表会直接抛错：启动顺序错了要当场看见，不能悄悄按中文显示。

import type { UiLanguage } from "../ipc/config";

let active: UiLanguage | null = null;

/** 定下本次运行的界面语言。只能定一次；再定成别的语言是装配错误，抛出。 */
export function setActiveLanguage(language: UiLanguage): void {
  if (active !== null && active !== language) throw new Error(`界面语言已经定为 ${active}，不能再改成 ${language}`);
  active = language;
}

/** 本次运行的界面语言。定下之前调用说明有模块在读到语言之前就求值了文案表，抛出。 */
export function activeLanguage(): UiLanguage {
  if (active === null) throw new Error("界面语言还没有定下：有模块在读到语言之前就求值了文案表");
  return active;
}

/** 测试与引导程序判断语言是否已定。 */
export function hasActiveLanguage(): boolean {
  return active !== null;
}

/** 字面量联合（两种以上取值，例如枚举）保留，单个字符串字面量放宽为 string。 */
type IsUnion<T, U = T> = T extends unknown ? ([U] extends [T] ? false : true) : never;

/** 函数返回的字符串就是文案：`on ? "已启用" : "已停用"` 推出的字面量联合也放宽，与表里的取值联合不同。 */
type CopyResult<R> = R extends string ? string : Copy<R>;

/**
 * 译表的形状：字符串放宽为任意字符串，函数保留参数、返回值同样放宽，对象、数组、元组逐项放宽。
 * 字面量联合（如 `value: UiLanguage`）保留，译表不能写错取值。
 */
export type Copy<T> = [T] extends [string]
  ? true extends IsUnion<T>
    ? T
    : string
  : T extends (...args: infer A) => infer R
    ? (...args: A) => CopyResult<R>
    : T extends object
      ? { readonly [K in keyof T]: Copy<T[K]> }
      : T;

/** 一个文案模块的整套译文：与简体中文源模块的导出同名、同形。 */
export type Translation<M> = { readonly [K in keyof M]: Copy<M[K]> };

/** 按本次运行的语言选出文案模块。返回值的类型就是简体中文源模块的类型，调用方的类型不变。 */
export function selectCopy<M extends object>(modules: { readonly "zh-CN": M } & { readonly [L in Exclude<UiLanguage, "zh-CN">]: Translation<NoInfer<M>> }): M {
  // 译表与源表同形由参数类型保证；字面量类型不同（译文不是那一句中文），只能断言回源表的类型
  return modules[activeLanguage()] as M;
}

let collator: Intl.Collator | null = null;

/** 名称排序：按本次运行的语言比较。Collator 第一次用到时建。 */
export function compareText(a: string, b: string): number {
  collator ??= new Intl.Collator(activeLanguage());
  return collator.compare(a, b);
}
