// 发现页的中文名：结果卡与资源详情什么时候用 MC 百科的中文名作标题。

import { activeLanguage } from "../../lib/i18n";

/** 对照表只收录简体中文名。语言设置要重载界面后才生效，标题与本次加载的文案保持一致。 */
export function showsZhName(): boolean {
  return activeLanguage() === "zh-CN";
}
