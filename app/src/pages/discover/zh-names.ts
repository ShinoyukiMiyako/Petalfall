// 发现页的中文名：结果卡与资源详情什么时候用 MC 百科的中文名作标题。

import type { Settings } from "../../domain/adapt";
import { textLanguage } from "../../domain/ui-language";
import { useLauncherSelector } from "../../state/launcher";
import type { LauncherState } from "../../state/store";

type Language = Settings["language"];

/**
 * 界面文案实际是 textLang 时是否用中文名作标题。对照表只有简体中文名，界面文案换成别的语言后，标题改回平台上的原名。
 * 配置还没读到（null）时按简体中文处理：那时界面文案就是简体中文，读到配置后标题也不必再换一次。
 */
export function showsZhName(textLang: Language | null): boolean {
  return textLang === null || textLang === "zh-CN";
}

/** 只取一个布尔：一页几百张结果卡各自订阅它，下载进度与游戏日志改动状态时卡片不跟着重渲染。 */
const selectShowZhName = (state: LauncherState): boolean => showsZhName(state.settings === null ? null : textLanguage(state.settings.language));

/** 结果卡与资源详情是否用中文名作标题。 */
export function useShowZhName(): boolean {
  return useLauncherSelector(selectShowZhName);
}
