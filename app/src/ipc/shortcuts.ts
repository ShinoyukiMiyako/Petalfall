// 桌面快捷方式：为实例、存档、服务器在桌面创建快捷方式，以及取走从快捷方式来的启动请求。
// 双击快捷方式时落樱带着启动参数打开；已经开着时由新进程把请求交给开着的那个。请求放在后端等着取，
// 后端收下请求时推 petalfall://external-launch（无负载），前端收到后调 takeExternalLaunches。

import { invoke, listen, type UnlistenFn } from "./bridge";
import type { QuickPlayArg } from "./launch";

export const EXTERNAL_LAUNCH_EVENT = "petalfall://external-launch";

/**
 * 一条启动请求。instance：启动 game_dir 里的实例 version_id，quick_play 不为空时直接进存档或服务器；
 * invalid：参数不是快捷方式的写法（手改过、被别的程序拼了参数），前端说明后不做任何事。
 */
export type ExternalLaunchDto = { kind: "instance"; version_id: string; game_dir: string; quick_play: QuickPlayArg | null } | { kind: "invalid" };

/**
 * 在桌面创建快捷方式，返回快捷方式的完整路径。实例（与要进的存档）须在当前游戏目录里：实例不在报 version_not_installed，
 * 存档不在报 world_not_found。name 用作文件名，同名文件已在时后端加序号，不覆盖。
 */
export const createDesktopShortcut = (versionId: string, quickPlay: QuickPlayArg | null, name: string): Promise<string> =>
  invoke<string>("create_desktop_shortcut", { versionId, quickPlay, name });

/** 取走等着办的启动请求，按来的先后；取过即清空。 */
export const takeExternalLaunches = (): Promise<ExternalLaunchDto[]> => invoke<ExternalLaunchDto[]>("take_external_launches");

export const onExternalLaunch = (handler: () => void): Promise<UnlistenFn> => listen<null>(EXTERNAL_LAUNCH_EVENT, () => handler());
