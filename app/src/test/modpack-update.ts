// 整合包就地更新的测试样本：Fabulously Optimized 从 6.4.1 更新到 6.5.0 的一份完整默认值（同一条线，加载器 0.16.9 → 0.16.10，
// Mod 新增 1、更新 3、移除 1）。组件测试经 ipc.overrides 返回它们，不依赖假后端；要别的情形时传 over 覆盖顶层字段。
// Mod 文件名沿用假后端导入整合包时的写法（<整合包 slug>-mod-NNN.jar），Mod 页的标记与假后端的实例对得上。

import type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../ipc/modpack";
import type {
  HistoryModDto,
  ModpackHistoryEntryDto,
  ModpackPlanDto,
  ModpackSyncOutcomeDto,
  ModpackSyncStatusDto,
  ModpackVersionDto,
  PackVersionRefDto,
  PlanModDto,
} from "../ipc/modpack-sync";

const PROJECT_ID = "1KVo5zza";
const INSTANCE_ID = "Fabulously Optimized";
/** 6.5.0 更新完成的时刻。 */
const UPDATED_AT = Date.UTC(2026, 10, 21, 8, 0);

const CURRENT: PackVersionRefDto = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-10-25T00:00:00Z" };
const TARGET: PackVersionRefDto = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T00:00:00Z" };

const modPath = (n: number) => `mods/fabulously-optimized-mod-${String(n).padStart(3, "0")}.jar`;

function planMod(n: number, title: string, projectId: string): PlanModDto {
  const path = modPath(n);
  return { path, file_name: path.slice("mods/".length), project_id: projectId, title, provenance: "platform" };
}

function historyMod(n: number, title: string, projectId: string): HistoryModDto {
  return { path: modPath(n), project_id: projectId, title, provenance: "platform" };
}

const ADDED = [{ n: 42, title: "Sodium Extra", projectId: "PtjYWJkn" }] as const;
const UPDATED = [
  { n: 1, title: "Sodium", projectId: "AANobbMI" },
  { n: 2, title: "Lithium", projectId: "gvQqBUqZ" },
  { n: 3, title: "Fabric API", projectId: "P7dR8mSH" },
] as const;
const REMOVED = [{ n: 41, title: "Enhanced Block Entities", projectId: "OVuFYfre" }] as const;
const BUNDLED_CHANGED = ["config/fabulously-optimized/defaults.json", "config/yosbr/options.txt"];
const SOFT_KEPT = ["config/sodium-options.json"];

const BRIEF_650: ModpackVersionBriefDto = {
  version_id: TARGET.version_id,
  version_number: "6.5.0",
  name: "Fabulously Optimized 6.5.0",
  release_channel: "release",
  date_published: "2026-11-20T00:00:00Z",
  game_versions: ["1.21.1"],
  loaders: ["fabric"],
};

/** 导入后还没更新过：记录来自导入，跟随级别为提示，没有备份。 */
export function modpackSyncStatusDto(over: Partial<ModpackSyncStatusDto> = {}): ModpackSyncStatusDto {
  return {
    ledger: "import",
    platform: "modrinth",
    project_id: PROJECT_ID,
    current: { ...CURRENT },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.9" },
    pack_sha512_known: true,
    level: "prompt",
    paused: null,
    delisted: null,
    modified_versions: [],
    pending: null,
    backups: { pack: [], player_bytes: 0, total_bytes: 0 },
    rollback_target: null,
    managed_mods: UPDATED.map(({ n, projectId }) => {
      const path = modPath(n);
      return { path, file_name: path.slice("mods/".length), disabled: false, modified: false, project_id: projectId };
    }),
    ...over,
  };
}

/** 版本下拉里的 6.5.0：同一条线、比当前新。 */
export function modpackVersionDto(over: Partial<ModpackVersionDto> = {}): ModpackVersionDto {
  return { version: { ...BRIEF_650 }, same_line: true, current: false, newer: true, modified_after_publish: false, ...over };
}

/** 刚查过：同一条线上有 6.5.0，当前版本仍在平台的版本列表里。 */
export function modpackUpdateCheckDto(over: Partial<Extract<ModpackUpdateCheckDto, { kind: "checked" }>> = {}): Extract<ModpackUpdateCheckDto, { kind: "checked" }> {
  return { kind: "checked", checked_at_ms: Date.now(), newer: { ...BRIEF_650 }, other_line: null, current_listed: true, ...over };
}

/** 6.4.1 → 6.5.0 的计划：没有要确认的理由，不补账，一份配置因玩家改过而保留。 */
export function modpackPlanDto(over: Partial<ModpackPlanDto> = {}): ModpackPlanDto {
  return {
    from: { ...CURRENT },
    target: { ...TARGET },
    pack_sha512: "5f".repeat(64),
    pack_bytes: 2_458_624,
    digest: "fo-650:0:0:0:r1",
    line: { from: { minecraft: "1.21.1", loader: "fabric" }, to: { minecraft: "1.21.1", loader: "fabric" }, change: "loader_version", loader_from: "0.16.9", loader_to: "0.16.10" },
    download_bytes: 9_437_184,
    backfill: null,
    counts: { add: 1, update: 3, remove: 1, unlink: 0, adopt: 0, keep: SOFT_KEPT.length, unchanged: 37 },
    added: ADDED.map(({ n, title, projectId }) => planMod(n, title, projectId)),
    updated: UPDATED.map(({ n, title, projectId }) => planMod(n, title, projectId)),
    removed: REMOVED.map(({ n, title, projectId }) => planMod(n, title, projectId)),
    older: [],
    bundled_changed: [...BUNDLED_CHANGED],
    scripts_changed: 0,
    player_replaced: [],
    soft_kept: [...SOFT_KEPT],
    not_placed: [],
    disabled_kept: 0,
    disabled_maybe_reenabled: [],
    extra_mods: 0,
    recently_delisted: false,
    reasons: [],
    ...over,
  };
}

/** 6.4.1 → 6.5.0 那次更新留下的记录。 */
export function modpackHistoryEntryDto(over: Partial<ModpackHistoryEntryDto> = {}): ModpackHistoryEntryDto {
  return {
    id: "fo-history-1",
    at: UPDATED_AT,
    kind: "update",
    from: { ...CURRENT },
    to: { ...TARGET },
    minecraft_from: "1.21.1",
    minecraft_to: "1.21.1",
    loader_from: { kind: "fabric", version: "0.16.9" },
    loader_to: { kind: "fabric", version: "0.16.10" },
    added: ADDED.map(({ n, title, projectId }) => historyMod(n, title, projectId)),
    updated: UPDATED.map(({ n, title, projectId }) => historyMod(n, title, projectId)),
    removed: REMOVED.map(({ n, title, projectId }) => historyMod(n, title, projectId)),
    bundled_changed: [...BUNDLED_CHANGED],
    scripts_changed: 0,
    player_backed_up: [],
    soft_kept: [...SOFT_KEPT],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: ["fo-backup-641"],
    update_notes: null,
    ...over,
  };
}

/** 更新到 6.5.0 的任务结果：加载器换了版本，没有未处理的文件。 */
export function modpackSyncOutcomeDto(over: Partial<ModpackSyncOutcomeDto> = {}): ModpackSyncOutcomeDto {
  return { instance_id: INSTANCE_ID, version: { ...TARGET }, history_id: "fo-history-1", loader_changed: true, backup_ids: ["fo-backup-641"], unlinked: [], ...over };
}
