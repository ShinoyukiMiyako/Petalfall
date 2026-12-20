// 界面语言的译文状况：哪些语言已有译文，设置为某种语言时界面文案实际是什么语言。
// 入口按它定下本次运行的语言与 <html lang>，设置页按它决定语言下拉里给哪些语言，两处同一份。入口在读到语言之前就加载
// 这份模块，它不能引文案表。

import { UI_LANGUAGES, type UiLanguage } from "../ipc/config";

/** 已有译文的界面语言。新加一种语言时，译文齐了再加进来，界面语言与设置页的语言下拉随之跟上。 */
const TRANSLATED: ReadonlySet<UiLanguage> = new Set<UiLanguage>(["zh-CN", "en-US", "zh-TW"]);

/** 没有译文时界面文案落回的语言，与 index.html 自带的 lang 一致。 */
const SOURCE_TEXT_LANG: UiLanguage = "zh-CN";

/** 设置为 language 时界面文案实际所用的语言。 */
export function textLanguage(language: UiLanguage): UiLanguage {
  return isTranslated(language) ? language : SOURCE_TEXT_LANG;
}

/** 这种语言的译文是否已放开（覆盖测试据此要求译表齐全）。 */
export function isTranslated(language: UiLanguage): boolean {
  return TRANSLATED.has(language);
}

/** 有译文的语言里，界面上可选的那些，按 UI_LANGUAGES 的顺序。只有一种时不显示语言选项。 */
export const OFFERED_LANGUAGES: readonly UiLanguage[] = UI_LANGUAGES.filter(isTranslated);
