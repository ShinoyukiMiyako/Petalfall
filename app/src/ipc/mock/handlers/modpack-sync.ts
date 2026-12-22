// 整合包就地更新的假后端：状态、版本表、计划、更新、回到上一版、处理中断的操作、更新记录、清备份与跟随级别，
// 外加给界面测出路用的故障注入。版本表与逐版文件清单来自 modpack-sync-fixtures；第一步的新版本检查在 handlers/modpack 里，
// 算法与它记下的信号在这里。
//
// 盘上的样子分两处：mods/ 顶层的 jar 以 Mod 领域（handlers/mods）的文件表为准，玩家在 Mod 页删掉、停用的这里都看得到；
// 其余落点（配置）浏览器里没有磁盘，被玩家改过、已经不在的记在状态里的两张表上。计划按后端的三档策略表逐个落点合并
// 「整合包新版要的、整合包记录里的、盘上的」，只保留夹具用得到的那几格；内容核对只看落点（mods/ 下与可执行扩展名），
// 不读文件头。整合包的版本号只经 setMockInstanceModpack 改。
//
// 更新与回到上一版都先写下未完成（两端的整份状态），落地成功再清掉：停在半途时启动被拒，继续完成换上后一端，
// 回到中断前的版本换回前一端。状态按实例名存、不分大小写，与后端放在实例目录里一致，改名、删除、移动由实例领域通知过来。
//
// 自托管签名整合包的实例没有平台整合包记录，绑定在 handlers/pack-signed-card：状态、更新与回到上一版照样走这里，
// 版本 id 是 signed-<期号>-<序号>。账本记着的版本与服主最新的那一版在订阅时由 seedMockSignedSync 种下；更新只能到绑定上
// 见过的那一版，不算计划，摘要哈希即启动前检查交出的那份；落地之后结算绑定。

import type { MockHandlers } from "../types";
import { syncStatus, listVersions, updateHistory, clearBackups, setFollowLevel, identifyOrigin } from "./modpack-sync/management";
import { planModpackUpdate } from "./modpack-sync/plan";
import { updateModpack, rollbackModpack, finishModpackUpdate, adoptableFiles, adoptModpackFiles } from "./modpack-sync/operations";

export {
  type MockFileUnavailableState,
  type MockModpackFault,
  setMockModpackFault,
  type MockSignedRelease,
  ensureNoMockModpackPending,
  renameMockModpackSync,
  forgetMockModpackSync,
  reset,
  persist,
} from "./modpack-sync/state";
export {
  checkMockModpackUpdate,
  recordMockModpackImport,
  type MockModpackSeed,
  seedMockModpackState,
  seedMockSignedSync,
  seedMockModpackHistory,
  syncMockAutoFollowState,
} from "./modpack-sync/management";
export { FO_CF_PROJECT_ID } from "./modpack-sync/plan";

export const handlers: MockHandlers = {
  modpack_sync_status: syncStatus,
  list_modpack_versions: listVersions,
  plan_modpack_update: planModpackUpdate,
  update_modpack: updateModpack,
  rollback_modpack: rollbackModpack,
  finish_modpack_update: finishModpackUpdate,
  modpack_update_history: updateHistory,
  modpack_adoptable_files: adoptableFiles,
  adopt_modpack_files: adoptModpackFiles,
  clear_modpack_backups: clearBackups,
  set_modpack_follow_level: setFollowLevel,
  identify_modpack_origin: identifyOrigin,
};
