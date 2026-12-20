// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

// 入口：先向后端读界面语言并定下来，再加载其余模块（boot.tsx）。文案模块在求值时就按语言选表，提前求值会直接抛错，
// 所以这里静态引入的只有桥、语言与品牌常量，它们能静态引到的模块也都不引文案表。
// 语言读不出来时按简体中文画错误页，正文是读取时的错误：那是前后端契约坏了，不能悄悄按中文继续。
// 开发构建在纯浏览器里看界面时，模拟后端的状态存进 localStorage，刷新不回到首次启动向导；必须在第一条命令之前启用。

import "./styles/theme.css";
import { textLanguage } from "./domain/ui-language";
import { inTauri } from "./ipc/bridge";
import { getUiLanguage } from "./ipc/config";
import { APP_SLUG } from "./lib/app-info";
import { activeLanguage, setActiveLanguage } from "./lib/i18n";

/** 存储里的模拟数据读不出时抛错进错误页：用 __sk.resetMockData() 清掉后会自动刷新。 */
async function enableBrowserMockPersistence(): Promise<void> {
  const mock = await import("./ipc/mock");
  mock.enableMockPersistence(window.localStorage, APP_SLUG);
  // 浏览器预览是给人看的：假导入、假导出放慢到每一步都看得清。测试不走这里，仍是快节奏
  const { setMockModpackPace } = await import("./ipc/mock/handlers/modpack");
  setMockModpackPace("preview");
  const { setMockForeignPace } = await import("./ipc/mock/handlers/foreign");
  setMockForeignPace("preview");
}

/** 定下本次运行的界面语言，还没有译文的语言落回简体中文。读不出来时返回那个错误，此时界面语言是简体中文；读到了返回 null。 */
async function settleLanguage(): Promise<unknown> {
  try {
    if (import.meta.env.DEV && !inTauri()) await enableBrowserMockPersistence();
    setActiveLanguage(textLanguage(await getUiLanguage()));
    return null;
  } catch (error) {
    setActiveLanguage("zh-CN");
    return error;
  }
}

async function start(container: HTMLElement): Promise<void> {
  const languageError = await settleLanguage();
  // 写的是文案实际所用的语言：浏览器按它选断行规则与字体，读屏按它选发音
  document.documentElement.lang = activeLanguage();
  const { boot } = await import("./boot");
  await boot(container, languageError);
}

const container = document.getElementById("root");
if (!container) throw new Error("index.html 缺少 #root 挂载点");
// 开发构建在应用里挂上 window.__sk（粉色面积、材质点缀位、花瓣状态、重置模拟数据），生产构建整段摇树移除；
// 加载失败的 rejection 直接进控制台。诊断模块会引到文案表，排在语言定下之后
void start(container).then(() => {
  if (import.meta.env.DEV) void import("./dev/diagnostics").then((m) => m.installDevDiagnostics());
});
