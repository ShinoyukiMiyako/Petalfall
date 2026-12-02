// 从其他启动器导入实例、读取其他启动器为各版本单独保存的设置，这两处用到的只读查询。key 都在 foreign 前缀下；
// 写入版本设置后由 store 的动作让 foreign:launcher-settings 失效。都是按需查询：弹窗没开、参数还没定时 key 为 null，不发请求。

import {
  previewForeignImport,
  previewLauncherSettings,
  scanForeignFolder,
  scanForeignLaunchers,
  type ForeignImportPreviewDto,
  type ForeignInstanceRef,
  type ForeignSourceDto,
  type LauncherSettingsPreviewDto,
} from "../../ipc/foreign";
import { useResource, type ResourceResult } from "../resource";

export type {
  ForeignImportPreviewDto,
  ForeignInstanceDto,
  ForeignInstanceRef,
  ForeignLauncher,
  ForeignSourceDto,
  IgnoredSettingDto,
  LauncherSettingsEntryDto,
  LauncherSettingsPreviewDto,
  MappedSettingsDto,
  SettingField,
  SettingsSource,
} from "../../ipc/foreign";
export { FOREIGN_INSTANCE_INVALID, FOREIGN_INSTANCE_UNSUPPORTED } from "../../ipc/foreign";

/** foreign:scan —— 默认位置的扫描结果；enabled 为假（弹窗没开）时不请求。 */
export function useForeignScan(enabled: boolean): ResourceResult<ForeignSourceDto[]> {
  return useResource(enabled ? "foreign:scan" : null, scanForeignLaunchers);
}

/** 用户所选文件夹的扫描查询 key：再次选中同一个文件夹前令其失效，按此刻盘面重读。 */
export function foreignFolderKey(path: string): string {
  return `foreign:folder:${path}`;
}

/** foreign:folder:<路径> —— 用户选的文件夹；path 为 null 时不请求。 */
export function useForeignFolder(path: string | null): ResourceResult<ForeignSourceDto> {
  return useResource(path === null ? null : foreignFolderKey(path), () => scanForeignFolder(need(path)));
}

/** 单个来源实例导入前确认的查询 key：选中实例进入确认页前令其失效，按此刻盘面重读。 */
export function foreignPreviewKey(source: ForeignInstanceRef): string {
  return `foreign:preview:${JSON.stringify(source)}`;
}

/** foreign:preview:<JSON.stringify(source)> —— 导入前确认；source 为 null 时不请求。 */
export function useForeignPreview(source: ForeignInstanceRef | null): ResourceResult<ForeignImportPreviewDto> {
  return useResource(source === null ? null : foreignPreviewKey(source), () => previewForeignImport(need(source)));
}

/** 版本设置预览的查询 key：store 写入后与切换游戏目录时让它失效，弹窗打开前也让它失效，三处共用这一个常量。 */
export const LAUNCHER_SETTINGS_RESOURCE = "foreign:launcher-settings";

/** foreign:launcher-settings —— 当前游戏目录里各实例由其他启动器单独保存的版本设置；enabled 为假时不请求。 */
export function useLauncherSettingsPreview(enabled: boolean): ResourceResult<LauncherSettingsPreviewDto> {
  return useResource(enabled ? LAUNCHER_SETTINGS_RESOURCE : null, previewLauncherSettings);
}

/** key 为 null 时 useResource 不会调 fetcher；真被调到说明 key 与参数脱节，当场报错。 */
function need<T>(value: T | null): T {
  if (value === null) throw new Error("未启用的查询不应发出请求");
  return value;
}
