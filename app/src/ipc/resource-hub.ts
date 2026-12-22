// 全局资源库：聚合当前游戏目录下全部实例的截图、资源包与光影，管理 .petalfall/shared 下的跨实例硬链接共享池。

import type { FailureReasonDto } from "./backend-reasons";
import { invoke } from "./bridge";
import type { PackKindDto } from "./packs";

export type { PackKindDto } from "./packs";

/** 全局截图时间轴中的一张截图。图片地址与实例截图共用材质协议的 /shot/<key> 与 /shot-thumb/<key>。 */
export interface GlobalScreenshotDto {
  key: string;
  file_name: string;
  /** 能看到这张截图的实例 id（按升序）；只存在于游戏根目录 screenshots/ 且暂无不隔离实例时为空数组。 */
  instance_ids: string[];
  /** 位于游戏根目录共用 screenshots/ 或由多个实例共享同一截图目录。 */
  shared: boolean;
  size_bytes: number;
  modified_ms: number;
  width: number | null;
  height: number | null;
}

/** 没有列进资源库的一个实例及其原因；其余实例照常列出。 */
export interface UnreadableInstanceDto {
  instance_id: string;
  reason: FailureReasonDto;
}

export interface GlobalScreenshotListDto {
  items: GlobalScreenshotDto[];
  /** 设置读不出、没有列进来的实例，按 id 升序。 */
  unreadable: UnreadableInstanceDto[];
}

export interface GlobalScreenshotTargetInput {
  /** null 表示游戏根目录下的 screenshots/。 */
  instance_id: string | null;
  file_name: string;
}

/** 一个包在单个实例中的挂载与启用情况。 */
export interface GlobalPackMountDto {
  instance_id: string;
  file_name: string;
  active: boolean;
  /** 与共享池中的文件指向同一份磁盘文件内容（硬链接或共用目录）。 */
  linked_to_pool: boolean;
  /** 该实例与游戏根目录或其他实例共用这个包所在的文件夹：未开启版本隔离，或文件夹联接到同一处。 */
  shared_workdir: boolean;
}

/** 全局汇总的一项资源包或光影（内容相同的 .zip 归为同一项；文件夹形式的包按工作目录独立列出）。 */
export interface GlobalPackItemDto {
  /** 列表里认行用，收进共享池、合并副本之后不变；不是摘要，不能拿来比对内容。 */
  key: string;
  file_name: string;
  description: string | null;
  /** pack.png 在材质协议 /pack-icon/ 下的取图键；没有图标时为 null。 */
  icon: string | null;
  is_dir: boolean;
  size_bytes: number;
  /** 已收录在 <游戏目录>/.petalfall/shared/<resourcepacks|shaderpacks> 共享池中。 */
  in_pool: boolean;
  pool_file_name: string | null;
  instances: GlobalPackMountDto[];
  /** 把独立副本合并为指向共享池的硬链接后可释放的重复字节数。 */
  reclaimable_bytes: number;
}

export interface GlobalPackCatalogDto {
  items: GlobalPackItemDto[];
  total_items: number;
  pooled_items: number;
  total_reclaimable_bytes: number;
  /** 共用同一个包文件夹的实例 id，每组至少两个；它们的挂载只能一起改。 */
  shared_folders: string[][];
  /** 设置或包列表读不出、没有列进来的实例，按 id 升序。 */
  unreadable: UnreadableInstanceDto[];
}

export interface DeduplicatePacksResultDto {
  merged_packs: number;
  replaced_copies: number;
  reclaimed_bytes: number;
}

export interface GlobalPackTargetInput {
  instance_id: string;
  file_name: string;
}

/** 汇总当前游戏目录下全部实例与根目录的截图（按真实路径去重，从新到旧排列）。 */
export const listAllScreenshots = (): Promise<GlobalScreenshotListDto> =>
  invoke<GlobalScreenshotListDto>("list_all_screenshots");

/** 在系统资源管理器中定位并选中一张截图；instanceId 为 null 时定位游戏根目录 screenshots/ 下的文件。 */
export const revealGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  invoke<void>("reveal_global_screenshot", { instanceId, fileName });

/** 将截图图像复制到系统剪贴板。 */
export const copyGlobalScreenshot = (instanceId: string | null, fileName: string): Promise<void> =>
  invoke<void>("copy_global_screenshot", { instanceId, fileName });

/** 将选中的截图移至系统回收站，返回实际移走的文件数。 */
export const trashGlobalScreenshots = (items: readonly GlobalScreenshotTargetInput[]): Promise<number> =>
  invoke<number>("trash_global_screenshots", { items: [...items] });

/** 汇总当前游戏目录共享池与全部实例的资源包或光影。 */
export const listGlobalPacks = (kind: PackKindDto): Promise<GlobalPackCatalogDto> =>
  invoke<GlobalPackCatalogDto>("list_global_packs", { kind });

/** 将本地 .zip 资源包或光影导入共享池，并按需通过硬链接挂载到选中的实例。 */
export const importSharedPacks = (kind: PackKindDto, paths: readonly string[], instanceIds: readonly string[]): Promise<void> =>
  invoke<void>("import_shared_packs", { kind, paths: [...paths], instanceIds: [...instanceIds] });

/** 将某个实例现有的 .zip 资源包或光影收录进共享池，将原文件替换为硬链接并按需挂载到更多实例。 */
export const promotePackToShared = (
  kind: PackKindDto,
  sourceInstance: string,
  fileName: string,
  instanceIds: readonly string[],
): Promise<void> =>
  invoke<void>("promote_pack_to_shared", { kind, sourceInstance, fileName, instanceIds: [...instanceIds] });

/**
 * 调整共享池中某个包挂载到哪些实例：新勾选的建立硬链接，取消勾选的从该实例移除并清理其启用项（池内主文件保留）。
 * 包文件夹就是共享池的实例不能取消，报 pack_folder_is_pool，其余实例也不改动；单独从它移除时 removeGlobalPack 同样如此。
 */
export const setSharedPackInstances = (
  kind: PackKindDto,
  poolFileName: string,
  instanceIds: readonly string[],
): Promise<void> =>
  invoke<void>("set_shared_pack_instances", { kind, poolFileName, instanceIds: [...instanceIds] });

/** 将各实例中哈希相同的重复 .zip 包统一收录进共享池并替换为硬链接（跳过正在运行游戏的实例）。 */
export const deduplicatePacksToShared = (kind: PackKindDto): Promise<DeduplicatePacksResultDto> =>
  invoke<DeduplicatePacksResultDto>("deduplicate_packs_to_shared", { kind });

/** 将指定实例中的包和/或共享池中的主文件移至系统回收站，并同步清理对应实例的启用状态。 */
export const removeGlobalPack = (
  kind: PackKindDto,
  poolFileName: string | null,
  instanceTargets: readonly GlobalPackTargetInput[],
  removeFromPool: boolean,
): Promise<void> =>
  invoke<void>("remove_global_pack", {
    kind,
    poolFileName,
    instanceTargets: [...instanceTargets],
    removeFromPool,
  });
