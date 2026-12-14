// 首帧流程，由入口在定下界面语言之后加载。窗口以不可见状态创建：先检查 WebView2 能力、加载字体、并行读外观偏好、界面形状
// （首帧占位用）、使用须知（须知文件与本机确认过的版本，决定这次要不要先展示须知）与实例名能用的字符、把明暗与强调色写到 <html>、
// 预载主页模块，再渲染；
// 首帧布局完成后的下一帧才显示窗口（要展示须知时由须知页显示，否则由外壳在知道要不要进首次启动向导之后显示），
// 用户看不到任何中间态（夜樱下没有白帧）。须知读不出来同样进错误页：不能当成这次不用展示。
// 任何一步失败都渲染错误页并照常显示窗口；后端另有 3 秒兜底显示，保证前端异常时窗口不会永远不可见。

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App, { prepareApp } from "./App";
import { BOOT_FAILURE_COPY } from "./copy/flows";
import { setDateLocale } from "./domain/format";
import { loadNameCharset } from "./ipc/instances";
import { activeLanguage } from "./lib/i18n";
import { ErrorScreen } from "./shell/ErrorScreen";
import { applyTier, tierOf } from "./shell/tier";
import { RevealWindow } from "./shell/window";
import { DEFAULT_APPEARANCE, applyAppearance, loadAppearance, readSystemPreferences } from "./state/appearance";
import { loadUiShape } from "./state/ui-shape";
import { loadUsageNoticeState } from "./state/usage-notice";
import { loadFonts } from "./styles/fonts";

/** WebView2 过旧（Chromium 111 以前）时缺少 color-mix 与容器查询，令牌与页面排版都会失效。 */
class UnsupportedWebViewError extends Error {
  constructor(missing: string[]) {
    super(BOOT_FAILURE_COPY.unsupported.missing(missing));
    this.name = "UnsupportedWebViewError";
  }
}

function assertWebViewSupport(): void {
  const missing: string[] = [];
  if (!CSS.supports("color", "color-mix(in srgb, red 50%, blue)")) missing.push("color-mix()");
  if (!CSS.supports("container-type", "inline-size")) missing.push("container-type");
  if (missing.length > 0) throw new UnsupportedWebViewError(missing);
}

/** 渲染应用，或在任何一步失败时渲染错误页。languageError 是入口读界面语言时的错误，没有为 null；有就直接画错误页。 */
export async function boot(container: HTMLElement, languageError: unknown): Promise<void> {
  const root = createRoot(container);
  applyTier(tierOf(window.innerWidth));
  const system = readSystemPreferences();
  try {
    if (languageError !== null) throw languageError;
    setDateLocale(activeLanguage());
    assertWebViewSupport();
    await loadFonts();
    // 外观与界面形状只读后端内存，实例名能用的字符由后端查一遍系统代码页，须知是产物里的一份小文件，并行读不多等一个往返；
    // 任一样读不出都进错误页
    const [appearance, uiShape, usageNotice] = await Promise.all([loadAppearance(), loadUiShape(), loadUsageNoticeState(), loadNameCharset()]);
    applyAppearance(appearance, system);
    await prepareApp();
    root.render(
      <StrictMode>
        <App appearance={appearance} uiShape={uiShape} usageNotice={usageNotice} />
      </StrictMode>,
    );
  } catch (error) {
    // 最外层统一兜底：外壳还没渲染，错误只能在这里接住并整屏显示原文
    console.error("启动失败", error);
    applyAppearance(DEFAULT_APPEARANCE, system);
    const copy = error instanceof UnsupportedWebViewError ? BOOT_FAILURE_COPY.unsupported : BOOT_FAILURE_COPY.failed;
    root.render(
      <StrictMode>
        <RevealWindow>
          <ErrorScreen title={copy.title} body={copy.body} error={error} />
        </RevealWindow>
      </StrictMode>,
    );
  }
}
