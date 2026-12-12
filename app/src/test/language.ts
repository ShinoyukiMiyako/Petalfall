// vitest.config.ts 里排在第一位的 setupFiles：按测试所在的项目定下界面语言。文案模块在求值时就按语言选表，
// 所以要赶在别的任何模块之前。用例自己 vi.resetModules() 之后重新加载的 lib/i18n 是另一份，语言要自己再定。
import { inject } from "vitest";
import type { UiLanguage } from "../ipc/config";
import { setActiveLanguage } from "../lib/i18n";

declare module "vitest" {
  interface ProvidedContext {
    /** 这个测试项目跑哪种界面语言，由 vitest.config.ts 的各项目给出。 */
    uiLanguage: UiLanguage;
  }
}

setActiveLanguage(inject("uiLanguage"));
