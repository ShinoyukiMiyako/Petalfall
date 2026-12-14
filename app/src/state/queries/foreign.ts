// 从其他启动器导入实例、读取其他启动器为各版本单独保存的设置，这两处用到的只读查询。key 都在 foreign 前缀下；
// 写入版本设置后由 store 的动作让 foreign:launcher-settings 失效。都是按需查询：弹窗没开、参数还没定时 key 为 null，不发请求。
// 后端给的原因与不导入的组件是种类加参数，在这里写成当前语言的句子，组件拿到的都是字符串。

import { failureReasonText, foreignBrokenReasonText, ignoredReasonText, unsupportedComponentText } from "../../copy/backend-reasons";
import type { IgnoredReasonDto, UnsupportedComponentDto } from "../../ipc/backend-reasons";
import { isIpcError } from "../../ipc/errors";
import {
  FOREIGN_INSTANCE_UNSUPPORTED,
  previewForeignImport,
  previewLauncherSettings,
  scanForeignFolder,
  scanForeignLaunchers,
  type ForeignImportPreviewDto,
  type ForeignInstanceDto,
  type ForeignInstanceRef,
  type ForeignInstanceUnsupportedDetail,
  type ForeignSourceDto,
  type LauncherSettingsPreviewDto,
  type MappedSettingsDto,
  type RawForeignImportPreview,
  type RawForeignSource,
  type RawLauncherSettingsPreview,
} from "../../ipc/foreign";
import { useResource, type ResourceResult } from "../resource";

export type {
  ForeignBrokenDto,
  ForeignImportPreviewDto,
  ForeignInstanceDto,
  ForeignInstanceRef,
  ForeignLauncher,
  ForeignSourceDto,
  ProfileKind,
  IgnoredSettingDto,
  LauncherSettingsEntryDto,
  LauncherSettingsPreviewDto,
  MappedSettingsDto,
  SettingField,
  SettingsSource,
} from "../../ipc/foreign";
export { FOREIGN_INSTANCE_INVALID, FOREIGN_INSTANCE_UNSUPPORTED } from "../../ipc/foreign";

const wordedInstance = (raw: ForeignInstanceDto<UnsupportedComponentDto>): ForeignInstanceDto => ({ ...raw, unsupported: raw.unsupported.map(unsupportedComponentText) });

const wordedSettings = (raw: MappedSettingsDto<IgnoredReasonDto>): MappedSettingsDto => ({
  ...raw,
  ignored: raw.ignored.map(({ key, reason }) => ({ key, reason: ignoredReasonText(reason) })),
});

const wordedSource = (raw: RawForeignSource): ForeignSourceDto => ({
  ...raw,
  instances: raw.instances.map(wordedInstance),
  broken: raw.broken.map((broken) => ({ ...broken, reason: foreignBrokenReasonText(broken.reason) })),
});

const wordedImportPreview = (raw: RawForeignImportPreview): ForeignImportPreviewDto => ({ ...raw, instance: wordedInstance(raw.instance), mapped: wordedSettings(raw.mapped) });

const wordedLauncherSettings = (raw: RawLauncherSettingsPreview): LauncherSettingsPreviewDto => ({
  ...raw,
  entries: raw.entries.map((entry) => ({ ...entry, changes: wordedSettings(entry.changes) })),
  broken: raw.broken.map((broken) => ({ ...broken, reason: failureReasonText(broken.reason) })),
});

/** foreign:scan —— 默认位置的扫描结果；enabled 为假（弹窗没开）时不请求。 */
export function useForeignScan(enabled: boolean): ResourceResult<ForeignSourceDto[]> {
  return useResource(enabled ? "foreign:scan" : null, async () => (await scanForeignLaunchers()).map(wordedSource));
}

/** 用户所选文件夹的扫描查询 key：再次选中同一个文件夹前令其失效，按此刻盘面重读。 */
export function foreignFolderKey(path: string): string {
  return `foreign:folder:${path}`;
}

/** foreign:folder:<路径> —— 用户选的文件夹；path 为 null 时不请求。 */
export function useForeignFolder(path: string | null): ResourceResult<ForeignSourceDto> {
  return useResource(path === null ? null : foreignFolderKey(path), async () => wordedSource(await scanForeignFolder(need(path))));
}

/** 选的文件夹是游戏目录时后端给的原因：其他启动器的（game_directory），或已是落樱当前的、设置里已添加的。 */
export type GameDirectoryRefusal = "game_directory" | "current_game_directory" | "added_game_directory";

/**
 * 选的文件夹是游戏目录：后端以 foreign_instance_unsupported 拒绝、原因为上面三种之一，交回是哪一种，别的错误为 null。这不是读不出，
 * 而是该到「游戏目录」中切换到或添加它，或者它本来就是当前游戏目录。前后端同包发布，这个错误码不带原因是违约，抛出。
 */
export function gameDirectoryRefusalOf(error: unknown): GameDirectoryRefusal | null {
  if (!isIpcError(error) || error.code !== FOREIGN_INSTANCE_UNSUPPORTED) return null;
  if (typeof error.detail !== "object" || error.detail === null) throw new Error(`后端错误 ${error.code} 没有带原因：${error.message}`);
  const { reason } = error.detail as ForeignInstanceUnsupportedDetail;
  switch (reason.kind) {
    case "game_directory":
    case "current_game_directory":
    case "added_game_directory":
      return reason.kind;
    default:
      return null;
  }
}

/** 单个来源实例导入前确认的查询 key：选中实例进入确认页前令其失效，按此刻盘面重读。 */
export function foreignPreviewKey(source: ForeignInstanceRef): string {
  return `foreign:preview:${JSON.stringify(source)}`;
}

/** foreign:preview:<JSON.stringify(source)> —— 导入前确认；source 为 null 时不请求。 */
export function useForeignPreview(source: ForeignInstanceRef | null): ResourceResult<ForeignImportPreviewDto> {
  return useResource(source === null ? null : foreignPreviewKey(source), async () => wordedImportPreview(await previewForeignImport(need(source))));
}

/** 批量确认里的一项：来源实例，及是否不算存档目录（共用游戏文件夹、存档随别的实例导入时）。 */
export interface ForeignBatchItem {
  source: ForeignInstanceRef;
  skipSaves: boolean;
}

/** 批量导入前确认的查询 key：进入批量确认前令其失效，按此刻盘面重读。 */
export function foreignBatchKey(items: readonly ForeignBatchItem[]): string {
  return `foreign:batch:${JSON.stringify(items)}`;
}

/**
 * foreign:batch:<JSON.stringify(items)> —— 一次勾选的几个来源实例逐个导入前确认，与 items 一一对应；items 为 null 时不请求。
 * 各项各自成败：一个读不出不连累别的；重试时整批重读。
 */
export function useForeignBatchPreview(items: readonly ForeignBatchItem[] | null): ResourceResult<PromiseSettledResult<ForeignImportPreviewDto>[]> {
  return useResource(items === null ? null : foreignBatchKey(items), () =>
    Promise.allSettled(need(items).map(async ({ source, skipSaves }) => wordedImportPreview(await previewForeignImport(source, skipSaves)))),
  );
}

/** 版本设置预览的查询 key：store 写入后与切换游戏目录时让它失效，弹窗打开前也让它失效，三处共用这一个常量。 */
export const LAUNCHER_SETTINGS_RESOURCE = "foreign:launcher-settings";

/** foreign:launcher-settings —— 当前游戏目录里各实例由其他启动器单独保存的版本设置；enabled 为假时不请求。 */
export function useLauncherSettingsPreview(enabled: boolean): ResourceResult<LauncherSettingsPreviewDto> {
  return useResource(enabled ? LAUNCHER_SETTINGS_RESOURCE : null, async () => wordedLauncherSettings(await previewLauncherSettings()));
}

/** key 为 null 时 useResource 不会调 fetcher；真被调到说明 key 与参数脱节，当场报错。 */
function need<T>(value: T | null): T {
  if (value === null) throw new Error("未启用的查询不应发出请求");
  return value;
}
