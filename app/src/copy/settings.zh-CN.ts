// 全局设置项选项文案的简体中文源表：设置页与首次启动向导共用同一套，两处说法始终一致。

import type { AccentName, AppearanceMode } from "../domain/types";
import type { JavaSource } from "../ipc/java";
import { APP_NAME } from "../lib/app-info";
import type { UiReloadBlocker } from "../state/ui-reload";

/** 明暗三档；图标随取值固定（ui 的 MODE_ICON），这里只给名称与说明。 */
export const MODE_TEXT: Readonly<Record<AppearanceMode, { label: string; desc: string }>> = {
  day: { label: "日樱", desc: "浅粉白底，适合白天" },
  night: { label: "夜樱", desc: "深紫灰底与紫水晶点缀" },
  system: { label: "跟随系统", desc: "随 Windows 的浅色、深色模式切换" },
};

export const ACCENT_LABEL: Readonly<Record<AccentName, string>> = {
  sakura: "樱粉",
  amethyst: "紫水晶",
  moss: "青苔",
};

/** 探测到的 Java 从哪里来，显示为运行时旁的来源标签。 */
export const JAVA_SOURCE_LABEL: Readonly<Record<JavaSource, string>> = {
  managed: "托管",
  manual: "手动添加",
  registry: "注册表",
  java_home: "JAVA_HOME",
  common_dir: "常用目录",
  path: "PATH",
};

/** 常规分区「界面」卡片：语言下拉，以及选了另一种语言之后的重新加载。 */
export const INTERFACE_COPY = {
  title: "界面",
  language: "语言",
  reloadNote: "更改将在重新加载界面后生效",
  reload: "重新加载",
  /** 「重新加载」此刻不可用的原因。 */
  reloadBlocked: {
    tasks: "下载任务进行中，暂时无法重新加载",
    game: "游戏运行中，暂时无法重新加载",
    update: `${APP_NAME}更新进行中，暂时无法重新加载`,
  } satisfies Readonly<Record<UiReloadBlocker, string>>,
} as const;
