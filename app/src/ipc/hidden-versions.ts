// 依赖版本：实例库不列出的依赖版本目录（整合包导入与移动实例落下的原版与加载器版本，以及只给别的版本当基底的加载器版本）的列表与清理。
//
// delete_hidden_version 的拒绝：id 拼不进路径或已不是可清理的依赖版本报 invalid_argument（后者 detail.reason 为 not_hidden_version）；
// 正被导入、启动、补全或移动当作基底占着报 instance_busy；有要玩家先处理的继承者报 instance_has_dependents（detail.dependents）。

import { invoke } from "./bridge";
import type { InstanceActivity, LoaderDto } from "./instances";

export interface HiddenVersionDto {
  id: string;
  /** 原版版本号；版本 JSON 用不了或识别不出时为 null。 */
  mc_version: string | null;
  /** 原版或版本 JSON 用不了时为空。 */
  loaders: LoaderDto[];
  /** 版本 JSON 缺失或用不了。 */
  broken: boolean;
  /** 只计版本文件夹。 */
  size_bytes: number;
  /** 记在依赖版本记录里；为 false 的是别的启动器装的加载器版本，只列不删。 */
  recorded: boolean;
  /** 沿继承链依赖它、实例库里列出的实例，按 id 不分大小写升序。 */
  used_by: string[];
  /** recorded 且没有要玩家先处理的继承者。activity 非空时删除仍以 instance_busy 拒绝。 */
  removable: boolean;
  /** 此刻在它上面进行的事，含义同实例列表的 activity。 */
  activity: InstanceActivity | null;
}

export interface DeleteHiddenVersionOutcomeDto {
  /** 目录原先是否存在；不存在时只去掉了记录里的名字。 */
  existed: boolean;
}

/** 当前游戏目录里实例库不列出的依赖版本，按 id 不分大小写升序。 */
export const listHiddenVersions = (): Promise<HiddenVersionDto[]> => invoke<HiddenVersionDto[]>("list_hidden_versions");

/** 把一个依赖版本目录移至回收站并从依赖版本记录里去掉；成功后后端重选原版材质源。 */
export const deleteHiddenVersion = (id: string): Promise<DeleteHiddenVersionOutcomeDto> =>
  invoke<DeleteHiddenVersionOutcomeDto>("delete_hidden_version", { id });
