import type { MoveFollowUpReasonDto, StampProblemDto } from "../../../backend-reasons";
import { IpcError } from "../../../errors";
import {
  type DeletionPreviewDto,
  INSTANCE_MOVE_BLOCKED_ERROR_CODE,
  type DataFormatUnreadableDto,
  type GameDirDataTooNewDto,
  type MoveBlockerDto,
  type MoveFollowUpDto,
  type MoveOutcomeDto,
  type MovePreviewDto,
} from "../../../instances";
import type { InstallPhase } from "../../../../domain/types";
import type { MockArgs, MockHandlers } from "../../types";
import {
  addExtraDirectory,
  followMockSelection,
  isKnownMockGameDirectory,
  isMockPathWithin,
  mockDirectoryVersions,
  mockGameDir,
  mockGameDirectoryName,
  recordMockMovedVersions,
  samePath,
  validateMockMoveTarget,
} from "../config";
import { forgetMockUpgradeRecord, renameMockUpgradeRecord } from "../instance-upgrade";
import { forgetMockLaunchRecords, renameMockLaunchRecords, takeMockPlayRecordsFailure } from "../launch";
import { forgetMockModpackSync, renameMockModpackSync } from "../modpack-sync";
import { forgetMockMods, renameMockMods } from "../mods";
import { forgetMockPinnedInstance, renameMockPinnedInstance } from "../system";
import { beginMockTask, endMockTask } from "../tasks";
import { MB, backups, volumeOf, freeBytesOf, MOVE_MARGIN_BYTES, instances, pins, readyDto, replaceInstances, replacePins } from "./state";
import {
  requireInstance,
  mockInheritanceChain,
  dependentsOf,
  isolatedOf,
  str,
  acquireMockInstanceWithBases,
  activityOf,
  usedByOf,
  isSafeId,
  invalid,
  acquire,
  find,
  ensureNoDependents,
  checkMockName,
} from "./access";
import { versionJsonUnusable } from "./records";
import { fakeDownload, phase, sleep, MOCK_STEP_MS } from "./install";
import { instanceBackupsDir, mergeScope } from "./worlds";

/** 下一次改名时存档备份挪不动的原因；null 为照常。 */
let pendingBackupsMoveFailure: string | null = null;

/** 下一次改名时备份目录挪不动（模拟被别的程序占着）：改名照常落盘，备份留在旧名下，命令报 world_backups_not_moved。 */
export function failNextMockBackupsMove(cause = "拒绝访问。 (os error 5)"): void {
  pendingBackupsMoveFailure = cause;
}
/** 一个版本要的共用文件（库、资源、日志配置）的粗略量；目标里已有游戏文件时大多已在，只缺这个版本独有的那些。 */
const MOCK_DEPENDENCIES_FULL = { files: 3460, bytes: 712 * MB };
const MOCK_DEPENDENCIES_PARTIAL = { files: 186, bytes: 94 * MB };
/** 带过去的基底版本只有版本 JSON 与客户端 jar。 */
const MOCK_BASE_FILES = 2;
const MOCK_BASE_BYTES = 26 * MB;
/** 与后端同一份步骤表：跨卷先复制、读回校验再提交，同卷直接改名过去。 */
const MOVE_CROSS_VOLUME_PLAN: readonly InstallPhase[] = ["move_dependencies", "move_copy", "move_verify", "move_commit"];
const MOVE_SAME_VOLUME_PLAN: readonly InstallPhase[] = ["move_dependencies", "move_commit"];

/** 这一版认得的数据格式号，与后端第一个带这套机制的版本相同。 */
const MOCK_DATA_FORMAT = 1;

/** 假游戏目录里数据格式记号的问题：比这一版新（supported 取这一版的号），或记号读不懂。其余字段同对应的拦截项。 */
export type MockGameDirDataProblem =
  | ({ kind: "data_too_new" } & Omit<GameDirDataTooNewDto, "path" | "supported">)
  | ({ kind: "data_format_unreadable" } & Omit<DataFormatUnreadableDto<StampProblemDto>, "path">);

/** 登记过记号问题的假游戏目录；没登记的目录，记号与这一版相符或还没有记号。 */
let gameDirDataProblems: { path: string; problem: MockGameDirDataProblem }[] = [];

/**
 * 让一个假游戏目录的数据格式记号出问题（模拟被更新的版本用过，或记号文件坏了）：以它为目标的移动预检列出对应的拦截项，
 * 执行前的重新预检照样拦下。同一目录再登记一次换成新的问题。
 */
export function setMockGameDirDataProblem(path: string, problem: MockGameDirDataProblem): void {
  if (problem.kind === "data_too_new" && problem.found <= MOCK_DATA_FORMAT) throw new Error(`登记的数据格式号 ${problem.found} 不比这一版的 ${MOCK_DATA_FORMAT} 新`);
  gameDirDataProblems = [...gameDirDataProblems.filter((entry) => !samePath(entry.path, path)), { path, problem }];
}

/** 目标游戏目录的记号问题对应的拦截项；没登记过问题时为 null。 */
function dataFormatBlocker(target: string): MoveBlockerDto<StampProblemDto> | null {
  const entry = gameDirDataProblems.find((e) => samePath(e.path, target));
  if (entry === undefined) return null;
  const { problem } = entry;
  return problem.kind === "data_too_new" ? { ...problem, path: target, supported: MOCK_DATA_FORMAT } : { ...problem, path: target };
}

/** 随实例走的存档备份：备份区里按实例 id 分的那一层，与后端 instances/<id> 同一个口径。 */
function movedBackups(id: string): { count: number; bytes: number } {
  const book = backups[id];
  const lists = book === undefined ? [] : Object.values(book);
  return {
    count: lists.reduce((sum, list) => sum + list.length, 0),
    bytes: lists.reduce((sum, list) => sum + list.reduce((total, b) => total + b.size_bytes, 0), 0),
  };
}

function previewMove(id: string, rawTarget: string): MovePreviewDto<StampProblemDto> {
  const instance = requireInstance(id);
  if (instance.dto.status === "broken") throw versionJsonUnusable(instance);
  const target = validateMockMoveTarget(rawTarget);
  const source = mockGameDir();
  const sameVolume = volumeOf(source) === volumeOf(target);
  const targetVersions = mockDirectoryVersions(target);
  const inTarget = (name: string) => targetVersions.some((v) => v.toLowerCase() === name.toLowerCase());
  const chain = mockInheritanceChain(id);
  const basesToCopy = chain.filter((base) => !inTarget(base));
  const dependencies = targetVersions.length > 0 ? MOCK_DEPENDENCIES_PARTIAL : MOCK_DEPENDENCIES_FULL;
  const moved = movedBackups(id);
  const dependencyTotal = dependencies.bytes + basesToCopy.length * MOCK_BASE_BYTES;
  // 同卷只算补过去的共用文件；跨卷实例与备份也要复制一份
  const required = sameVolume ? dependencyTotal : dependencyTotal + instance.sizeBytes + moved.bytes;
  const available = freeBytesOf(target);
  const blockers: MoveBlockerDto<StampProblemDto>[] = [];
  // 目标就是原处或在实例目录里面时，别的检查都无从谈起
  if (samePath(target, source)) blockers.push({ kind: "same_directory" });
  else if (isMockPathWithin(target, `${source}\\versions\\${id}`)) blockers.push({ kind: "target_inside_source" });
  else {
    const dataFormat = dataFormatBlocker(target);
    if (dataFormat !== null) blockers.push(dataFormat);
    if (inTarget(id)) blockers.push({ kind: "name_taken" });
    const dependents = dependentsOf(id);
    if (dependents.length > 0) blockers.push({ kind: "has_dependents", dependents });
    if (required + MOVE_MARGIN_BYTES > available) blockers.push({ kind: "insufficient_space", needed: required + MOVE_MARGIN_BYTES, available });
  }
  return {
    id,
    source,
    target,
    target_name: mockGameDirectoryName(target),
    target_registered: isKnownMockGameDirectory(target),
    same_volume: sameVolume,
    instance_bytes: instance.sizeBytes,
    instance_files: instance.fileCount,
    backup_bytes: moved.bytes,
    backup_count: moved.count,
    dependency_files: dependencies.files,
    dependency_bytes: dependencies.bytes,
    bases_to_copy: basesToCopy,
    reused_bases: chain.filter(inTarget),
    missing_in_source: instance.dto.incomplete === null ? 0 : 12,
    required_bytes: required,
    available_bytes: available,
    isolated: isolatedOf(instance),
    blockers,
  };
}

/** 下一次移动提交后配置存不上的原因；null 为照常。 */
let pendingMoveConfigFailure: string | null = null;

/**
 * 下一次移动提交后配置存不上（模拟配置文件被占用）：与后端一样照成功返回，跟进项多一项 config；原目录里对它的引用
 * （侧栏固定、当前选中、固定服务器）不动，新目标也不记进游戏目录列表，留给下次打开时按移动日志补。
 */
export function failNextMockMoveConfig(cause = "拒绝访问。 (os error 5)"): void {
  pendingMoveConfigFailure = cause;
}

/** 下一次移动提交后目标的依赖版本记录改不了的原因；null 为照常。 */
let pendingMoveBaseRecordFailure: string | null = null;

/**
 * 下一次移动提交后目标的依赖版本记录里去不掉它（模拟记录文件被占用）：与后端一样照成功返回，跟进项多一项
 * base_record。假后端不模拟依赖版本记录，移过去的实例照常记在目标目录名下。
 */
export function failNextMockMoveBaseRecord(cause = "拒绝访问。 (os error 5)"): void {
  pendingMoveBaseRecordFailure = cause;
}

/** 一步里的假复制：文件数为 0 时这一步没有可报的下载。 */
async function fakeCopy(taskId: string, files: number, bytes: number): Promise<void> {
  if (files === 0) return;
  await fakeDownload(taskId, files, Math.round(bytes / files));
}

async function moveInstance(args: MockArgs): Promise<MoveOutcomeDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const source = str(args, "source");
  const rawTarget = str(args, "target");
  requireInstance(id);
  // 与后端一样，移动期间连同继承链上的基底一起占住：要从基底读客户端 jar 带过去，只读，基底的游戏在跑时照样能移
  const moveHold = acquireMockInstanceWithBases(id, "moving", mockInheritanceChain(id));
  try {
    beginMockTask(taskId);
  } catch (error) {
    moveHold.release();
    throw error;
  }
  try {
    // 发起之后切换过游戏目录：当前目录里同名的是另一个实例，别的检查都无从谈起
    if (!samePath(source, mockGameDir())) {
      const blocker: MoveBlockerDto = { kind: "source_changed" };
      throw new IpcError(INSTANCE_MOVE_BLOCKED_ERROR_CODE, `实例 ${id} 无法移动：当前游戏目录已更改，与发起移动时不同`, { id, blocker });
    }
    const preview = previewMove(id, rawTarget);
    const blocker = preview.blockers[0];
    if (blocker !== undefined) {
      throw new IpcError(INSTANCE_MOVE_BLOCKED_ERROR_CODE, `实例 ${id} 无法移动：${blocker.kind}`, { id, blocker });
    }
    const plan = preview.same_volume ? MOVE_SAME_VOLUME_PLAN : MOVE_CROSS_VOLUME_PLAN;
    phase(taskId, plan, "move_dependencies");
    await fakeCopy(taskId, preview.dependency_files + preview.bases_to_copy.length * MOCK_BASE_FILES, preview.dependency_bytes + preview.bases_to_copy.length * MOCK_BASE_BYTES);
    if (!preview.same_volume) {
      const files = preview.instance_files + preview.backup_count;
      const bytes = preview.instance_bytes + preview.backup_bytes;
      phase(taskId, plan, "move_copy");
      await fakeCopy(taskId, files, bytes);
      phase(taskId, plan, "move_verify");
      await fakeCopy(taskId, files, bytes);
    }
    phase(taskId, plan, "move_commit");
    // 提交开始后不再理会取消：这一步只等一拍，不查取消
    await sleep(MOCK_STEP_MS);
    replaceInstances(instances.filter((i) => i.dto.id !== id));
    forgetMockMods(id);
    forgetMockLaunchRecords(id);
    // 整合包记录、备份与更新记录在实例目录里，随实例一起走
    forgetMockModpackSync(id);
    forgetMockUpgradeRecord(id);
    const followUps: MoveFollowUpDto<MoveFollowUpReasonDto>[] = [];
    const failed = (text: string): MoveFollowUpReasonDto => ({ kind: "failed", cause: { kind: "other", text } });
    // 与改名共用同一处失败注入：游玩记录、存档备份没跟过去时照成功返回，记成待提示的一项
    const lag = takeMockPlayRecordsFailure();
    if (lag !== null) followUps.push({ kind: "play_records", reason: failed(lag) });
    const stuck = pendingBackupsMoveFailure;
    pendingBackupsMoveFailure = null;
    if (stuck === null) delete backups[id];
    else followUps.push({ kind: "world_backups", reason: failed(stuck) });
    const baseRecordFailure = pendingMoveBaseRecordFailure;
    pendingMoveBaseRecordFailure = null;
    if (baseRecordFailure !== null) followUps.push({ kind: "base_record", reason: failed(baseRecordFailure) });
    recordMockMovedVersions(preview.target, [id, ...preview.bases_to_copy]);
    // 配置在文件与记录都移好之后才改、才存；存不上同样照成功返回，原目录里的引用与目录列表都还是移动前的样子
    const configFailure = pendingMoveConfigFailure;
    pendingMoveConfigFailure = null;
    const registered = configFailure === null && !preview.target_registered;
    if (configFailure === null) {
      replacePins(pins.filter((pin) => pin !== id));
      forgetMockPinnedInstance(id);
      followMockSelection(id, null);
      if (registered) addExtraDirectory(preview.target_name, preview.target);
    } else followUps.push({ kind: "config", reason: failed(configFailure) });
    return { id, source: preview.source, target: preview.target, target_name: preview.target_name, registered, follow_ups: followUps };
  } finally {
    endMockTask(taskId);
    moveHold.release();
  }
}

export function resetMoveFailures(): void {
  pendingBackupsMoveFailure = null;
  pendingMoveConfigFailure = null;
  pendingMoveBaseRecordFailure = null;
  gameDirDataProblems = [];
}

export const lifecycleHandlers = {
  preview_instance_deletion: (args): DeletionPreviewDto => {
    const id = str(args, "id");
    const instance = requireInstance(id);
    return {
      id,
      worlds: instance.content.worlds,
      size_bytes: instance.sizeBytes,
      file_count: instance.fileCount,
      dependents: dependentsOf(id),
      activity: activityOf(id),
      used_by: usedByOf(id),
      backups_dir: instanceBackupsDir(id),
      backup_count: Object.values(backups[id] === undefined ? {} : backups[id]).reduce((sum, list) => sum + list.length, 0),
    };
  },

  delete_instance: (args) => {
    const id = str(args, "id");
    if (!isSafeId(id)) throw invalid("id", "unsafe_id", `实例 id 不合法：${JSON.stringify(id)}`, { id });
    const release = acquire(id, "deleting");
    try {
      const existed = find(id) !== undefined;
      if (existed) {
        ensureNoDependents(id);
        replaceInstances(instances.filter((i) => i.dto.id !== id));
        forgetMockMods(id);
      }
      // 目录已不在时也清：残留的记录会被之后新建的同名实例继承
      forgetMockLaunchRecords(id);
      forgetMockModpackSync(id);
      forgetMockUpgradeRecord(id);
      replacePins(pins.filter((pin) => pin !== id));
      forgetMockPinnedInstance(id);
      followMockSelection(id, null);
      const lag = takeMockPlayRecordsFailure();
      if (lag !== null) throw new IpcError("play_records_failed", `实例已删除，但游玩记录未能同步更新：${lag}`, { id, causes: [lag] });
      return { existed };
    } finally {
      release();
    }
  },

  rename_instance: (args) => {
    const id = str(args, "id");
    const newName = str(args, "newName");
    const releaseOld = acquire(id, "renaming");
    const sameKey = id.toLowerCase() === newName.toLowerCase();
    let releaseNew: () => void = () => {};
    try {
      if (!sameKey) releaseNew = acquire(newName, "renaming");
      const instance = requireInstance(id);
      checkMockName(newName, id, id);
      if (id === newName) return { id };
      ensureNoDependents(id);
      const misnamed = instance.misnamedJson;
      if (instance.dto.broken_reason?.kind === "missing_json" && misnamed !== null && misnamed.name === newName) {
        // 改成那份版本 JSON 的名字后，后端按 <id>/<id>.json 就认得出它；未完成标记在实例目录里，照旧留着
        instance.dto = { ...readyDto(newName, misnamed.mcVersion, misnamed.loaders, misnamed.javaMajor, instance.dto.created_at), incomplete: instance.dto.incomplete };
        instance.misnamedJson = null;
      } else {
        instance.dto = { ...instance.dto, id: newName };
      }
      renameMockMods(id, newName);
      renameMockUpgradeRecord(id, newName);
      renameMockLaunchRecords(id, newName);
      renameMockModpackSync(id, newName);
      // 隔离实例的备份按实例 id 分目录，改名时并到新名字下；共用的那一层不动
      const stuck = pendingBackupsMoveFailure;
      pendingBackupsMoveFailure = null;
      if (stuck === null) mergeScope(id, newName);
      replacePins(pins.map((pin) => (pin === id ? newName : pin)));
      renameMockPinnedInstance(id, newName);
      followMockSelection(id, newName);
      const lag = takeMockPlayRecordsFailure();
      if (lag !== null) {
        throw new IpcError("play_records_failed", `实例已重命名为「${newName}」，但游玩记录未能同步更新：${lag}`, { id, renamed_to: newName, causes: [lag] });
      }
      if (stuck !== null) {
        throw new IpcError("world_backups_not_moved", `实例已重命名为「${newName}」，但存档备份未能随之移动：${stuck}`, {
          id,
          renamed_to: newName,
          path: instanceBackupsDir(id),
          causes: [stuck],
        });
      }
      return { id: newName };
    } finally {
      releaseNew();
      releaseOld();
    }
  },
} satisfies MockHandlers;

export const moveHandlers = {
  preview_instance_move: (args) => previewMove(str(args, "id"), str(args, "target")),

  move_instance: moveInstance,
} satisfies MockHandlers;
