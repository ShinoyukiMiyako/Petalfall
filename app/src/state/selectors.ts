// 选择器：页面、外壳与启动层读状态的统一入口，避免各处自己拼同样的判断。

import type { Account, InstanceSummary } from "../domain/adapt";
import { SIDEBAR_PIN_LIMIT, USED_AUTH_SERVERS_LIMIT } from "../domain/limits";
import { canPlaceMods } from "../domain/local-files";
import type { LaunchAdmission, Task } from "../domain/types";
import { isLoadingPhase, isSessionActive, type SessionState } from "./session";
import type { LauncherState } from "./store";
import {
  COPY_WORLDS_COMMAND,
  copyWorldsTarget,
  DOWNLOADS_WHEN_RUNNING,
  EXPORT_WORLD_BACKUP_COMMAND,
  GAME_DIR_FREE_COMMANDS,
  IMPORT_WORLDS_COMMAND,
  INSTANCE_TASK_COMMANDS,
  isActiveTask,
  PUBLISH_PACK_COMMAND,
  queuePosition as taskQueuePosition,
  SWITCH_ISOLATION_COMMAND,
  WORLD_TASK_COMMANDS,
} from "./tasks";

export function activeAccount(state: LauncherState): Account | null {
  if (state.currentAccountId === null) return null;
  const account = state.accounts.find((a) => a.uuid === state.currentAccountId);
  if (account === undefined) throw new Error(`当前账户 ${state.currentAccountId} 不在账户列表里`);
  return account;
}

type Sessions = Pick<LauncherState, "sessions">;

/** 这个实例的会话（含已结束还停着的）；没有为 null。 */
export function sessionOf(state: Sessions, instanceId: string): SessionState | null {
  const found = state.sessions.find((s) => s.instanceId === instanceId);
  return found === undefined ? null : found;
}

/** 这个实例此刻占着游戏进程的会话（加载或运行中）；没有为 null。 */
export function activeSession(state: Sessions, instanceId: string): SessionState | null {
  const found = state.sessions.find((s) => s.instanceId === instanceId && isSessionActive(s));
  return found === undefined ? null : found;
}

/** 加载或运行中的各局，按开局先后。每次都是新数组，订阅时配 shallowArrayEqual。 */
export function activeSessions(state: Sessions): SessionState[] {
  return state.sessions.filter(isSessionActive);
}

export function anyGameActive(state: Sessions): boolean {
  return state.sessions.some(isSessionActive);
}

/** 正在加载的那一局；没有为 null。 */
export function loadingSession(state: Sessions): SessionState | null {
  const found = state.sessions.find((s) => isLoadingPhase(s.phase));
  return found === undefined ? null : found;
}

/**
 * 当前那一局：正在加载的 > 最后一条开局之后才崩溃、还没收起的（崩溃得最晚的）> 最后一条；没有会话为 null。
 * 命令面板的「当前实例」取它；状态岛点开后，加载走完时推满进度环的那一局、列表里加载那一行的百分数也按它算。
 * 崩溃卡要玩家看过才收起，排在运行中的局前面；但开局之前就停着的崩溃卡，玩家点启动时已经看到过，
 * 新开的那一局进入运行后排在它前面。两个时刻落在同一毫秒时分不出先后，按开局在后算。
 */
export function focusSession(state: Sessions): SessionState | null {
  const loading = loadingSession(state);
  if (loading !== null) return loading;
  const last = state.sessions.at(-1);
  if (last === undefined) return null;
  let crashed: SessionState | null = null;
  for (const s of state.sessions) {
    if (s.phase === "crashed" && s.phaseSince > last.startedAt && (crashed === null || s.phaseSince >= crashed.phaseSince)) crashed = s;
  }
  return crashed !== null ? crashed : last;
}

export function sessionById(state: Sessions, sessionId: string): SessionState | null {
  const found = state.sessions.find((s) => s.taskId === sessionId);
  return found === undefined ? null : found;
}

/**
 * 启动这个实例此刻会被哪条准入规则挡住，与后端会话表一致，后端的 busy 兜底：另一局正在加载；或者它不隔离、另一个也不隔离的
 * 实例正在加载或运行（两者的工作目录都是游戏目录）。它自己有活动会话时为 null（启动视图先按会话画）。隔离读不出（isolated
 * 为 null）时不判工作目录，交给后端。基底冲突不在这里，走实例锁（domain/instance-locks.ts）。
 */
export function launchAdmission(state: Pick<LauncherState, "sessions" | "instances">, inst: InstanceSummary): LaunchAdmission | null {
  if (activeSession(state, inst.id) !== null) return null;
  // 同一时刻只让一局加载，与游戏目录无关
  const loading = loadingSession(state);
  if (loading !== null) return { kind: "loading", by: loading.instanceId };
  if (inst.isolated !== false) return null;
  for (const s of state.sessions) {
    if (s.instanceId === inst.id || !isSessionActive(s)) continue;
    // 实例列表只有当前游戏目录的实例：接回的局来自别的游戏目录时不在列表里，它的工作目录不会是这个游戏目录
    const other = findInstance(state, s.instanceId);
    if (other !== undefined && other.isolated === false) return { kind: "working_dir", by: s.instanceId };
  }
  return null;
}

/**
 * 与这个实例共用工作目录、正有一局在加载或运行的另一个实例；没有为 null。两者都不隔离时才共用（工作目录都是游戏目录），
 * 与 launchAdmission 的 working_dir 同一口径；隔离读不出（isolated 为 null）时不判，交给后端。
 */
export function sharedWorkingDirGame(state: Pick<LauncherState, "sessions" | "instances">, inst: InstanceSummary): string | null {
  if (inst.isolated !== false) return null;
  for (const s of state.sessions) {
    if (s.instanceId === inst.id || !isSessionActive(s)) continue;
    const other = findInstance(state, s.instanceId);
    if (other !== undefined && other.isolated === false) return s.instanceId;
  }
  return null;
}

/** 按片订阅准入结果时的相等比较。 */
export function sameAdmission(a: LaunchAdmission | null, b: LaunchAdmission | null): boolean {
  if (a === null || b === null) return a === b;
  return a.kind === b.kind && a.by === b.by;
}

export function activeTasks(state: LauncherState): Task[] {
  return state.tasks.filter(isActiveTask);
}

/** 首次启动向导挂着：外壳只渲染向导，主界面（含设置页）没挂上。 */
export function onboardingActive(state: LauncherState): boolean {
  return state.firstRun === true;
}

/** 配置已读到，且这个构建没有任何可用的微软登录 client_id。配置还没读到时按可用算，真去登录时后端照样会拦下。 */
export function microsoftLoginUnavailable(state: LauncherState): boolean {
  return state.settings !== null && !state.settings.microsoftLoginAvailable;
}

/**
 * 游戏目录此刻有人在用：有游戏在加载或运行，或有排队、进行中的任务要读写游戏目录。凡是更改、切换游戏目录的入口都按它
 * （设置页、实例库、主页、移动完成的通知、快捷方式启动）；Java 下载与另存为的文件不在游戏目录里（GAME_DIR_FREE_COMMANDS），不挡切换。
 */
export function gameDirInUse(state: LauncherState): boolean {
  return anyGameActive(state) || state.tasks.some((t) => isActiveTask(t) && !GAME_DIR_FREE_COMMANDS.has(t.spec.command));
}

/**
 * 清理不再使用的库文件与资源文件期间照样能做的任务命令，与后端清理时放行的占用同一口径：装、更新 Mod 与资源、导出与发布整合包
 * 只改实例目录（后端记为 modifying），存档任务只碰存档与备份区（backing_up），Java 与另存为的文件不在游戏目录里。其余任务要读写
 * 库文件与资源文件，或者挪动、重写版本目录，清理途中会让「哪些文件有版本在用」变得不准，后端拒绝。
 */
const CLEANUP_ADMITTED_COMMANDS: ReadonlySet<string> = new Set([
  ...GAME_DIR_FREE_COMMANDS,
  ...WORLD_TASK_COMMANDS,
  EXPORT_WORLD_BACKUP_COMMAND,
  "install_mod",
  "install_mods",
  "install_resource",
  "update_mod",
  "update_mods",
  "export_modpack",
  PUBLISH_PACK_COMMAND,
]);

/** 此刻不能清理游戏目录里不再使用的文件：有游戏在加载或运行，或有排队、进行中的任务会碰共用的文件与版本目录。 */
export function unusedCleanupBusy(state: LauncherState): boolean {
  return anyGameActive(state) || state.tasks.some((t) => isActiveTask(t) && !CLEANUP_ADMITTED_COMMANDS.has(t.spec.command));
}

/** 活动任务里下载类的个数：本地打包与备份不能说成下载。 */
export function activeDownloads(state: LauncherState): number {
  return activeTasks(state).filter((t) => DOWNLOADS_WHEN_RUNNING[t.kind]).length;
}

export function findInstance(state: Pick<LauncherState, "instances">, id: string): InstanceSummary | undefined {
  return state.instances.find((i) => i.id === id);
}

/** 按 id 取实例；不存在时抛错（路由剪除保证页面拿不到已删除的 id）。 */
export function getInstance(state: LauncherState, id: string): InstanceSummary {
  const inst = findInstance(state, id);
  if (inst === undefined) throw new Error(`实例 ${id} 不存在`);
  return inst;
}

/**
 * 拖进窗口的存档、资源包与光影、数据包能放进的实例（安装中的没有可放的地方），当前选中的实例排第一，其余按实例列表的顺序。
 * 停在别处、没有指定实例时默认放进第一个。
 */
export function placeTargetIds(state: LauncherState): string[] {
  return selectedFirst(state, (i) => i.status !== "installing");
}

/** 拖进窗口的 Mod 能放进的实例，排法同 placeTargetIds。 */
export function modPlaceTargetIds(state: LauncherState): string[] {
  return selectedFirst(state, canPlaceMods);
}

function selectedFirst(state: LauncherState, accepts: (inst: InstanceSummary) => boolean): string[] {
  const ids = state.instances.filter(accepts).map((i) => i.id);
  const selected = state.selectedInstanceId;
  return selected !== null && ids.includes(selected) ? [selected, ...ids.filter((id) => id !== selected)] : ids;
}

/** 实例上未完成的、写整个目录的任务（新建、导入、补全）；装 Mod、导出整合包与存档任务不算。没有为 null。 */
export function activeInstallTask(state: LauncherState, instanceId: string): Task | null {
  const task = state.tasks.find((t) => t.instanceId === instanceId && isActiveTask(t) && INSTANCE_TASK_COMMANDS.has(t.spec.command));
  return task === undefined ? null : task;
}

/**
 * 安装中的实例此刻对应的任务：有未完成的写整个目录的任务（新建、导入、补全）就是它。只认这几种命令：实例上还可能挂着排在
 * 它前面的装 Mod、导出整合包或存档任务，取第一个活动任务会把它们的进度与步骤画成安装。没有时，这个实例最近一次写整个目录的
 * 任务若已完成，就是它结束后的那次重扫还没回来（状态层在这一段里照旧按安装中派生），给出这个已完成的任务，入口按满格画，
 * 不翻回排队。最近那次失败或取消了，或这次运行里没有这样的任务（后端报着在装）时为 null。只对状态是安装中的实例有意义。
 */
export function installTask(state: LauncherState, instanceId: string): Task | null {
  const active = activeInstallTask(state, instanceId);
  if (active !== null) return active;
  // 任务表按入队与重试的先后排：同一实例上写整个目录的任务互斥，排在最后的就是最近的那次
  let latest: Task | null = null;
  for (const t of state.tasks) if (t.instanceId === instanceId && INSTANCE_TASK_COMMANDS.has(t.spec.command)) latest = t;
  return latest !== null && latest.status === "done" ? latest : null;
}

/**
 * 「清除已结束」此刻能清掉的任务数：已结束的，扣掉落地中的（landingTaskIds）。新建与导入不论成败、补全成功之后，
 * 结束触发的那次重扫回来之前清除会留着它们（tasks 的 clearFinished）；计数要是算上，按钮在重扫回来前一直写着 1 且可点，
 * 点了却什么都不清。每次进度事件都要跑一遍：落地中的只有寥寥几条，建一次集合，按任务条数线性走完。
 */
export function clearableFinishedCount(state: LauncherState): number {
  const landing = new Set(state.landingTaskIds);
  let count = 0;
  for (const t of state.tasks) if (!isActiveTask(t) && !landing.has(t.id)) count += 1;
  return count;
}

/**
 * 这个实例上有备份、导出或恢复任务在排队或进行中的存档（文件夹名，去重后按码位排序）。只随任务的增减变，
 * 不随进度变：按 shallowArrayEqual 订阅不会跟着下载进度重渲染。
 */
export function busyWorlds(state: LauncherState, instanceId: string): string[] {
  const worlds = new Set<string>();
  for (const task of state.tasks) {
    // 导入带来的是新存档，不占已有的哪一个
    if (!isActiveTask(task) || task.instanceId !== instanceId || !WORLD_TASK_COMMANDS.has(task.spec.command) || task.spec.command === IMPORT_WORLDS_COMMAND) continue;
    if (task.spec.command === COPY_WORLDS_COMMAND || task.spec.command === SWITCH_ISOLATION_COMMAND) {
      const picked = task.spec.args.worlds;
      if (!Array.isArray(picked) || picked.some((w) => typeof w !== "string")) throw new Error(`任务 ${task.title} 的参数 worlds 应为字符串数组`);
      for (const world of picked as string[]) worlds.add(world);
      continue;
    }
    const world = task.spec.args.world;
    if (typeof world !== "string") throw new Error(`任务 ${task.title} 的参数 world 应为字符串`);
    worlds.add(world);
  }
  return [...worlds].sort();
}

/** 实例有排队或进行中的切换版本隔离任务：隔离设置要等它复制完才写，期间不能再改。只随任务的增减变。 */
export function isolationSwitching(state: LauncherState, instanceId: string): boolean {
  return state.tasks.some((task) => isActiveTask(task) && task.instanceId === instanceId && task.spec.command === SWITCH_ISOLATION_COMMAND);
}

/** 这个实例的存档上有任务在排队或进行中：本实例的存档任务，或别的实例往这里复制存档。只随任务的增减变。 */
export function savesTask(state: LauncherState, instanceId: string): boolean {
  const key = instanceId.toLowerCase();
  return state.tasks.some((task) => {
    if (!isActiveTask(task) || !WORLD_TASK_COMMANDS.has(task.spec.command)) return false;
    if (task.instanceId === instanceId) return true;
    const target = copyWorldsTarget(task);
    return target !== null && target.toLowerCase() === key;
  });
}

/**
 * 实例的存档此刻正被备份、恢复、导出、导入或复制，后端会以 instance_busy 拒绝启动：后端报着 backing_up，或者前端有它的
 * 存档任务在排队或进行中（列表是任务开始前扫的，排着的任务一开始就会占住实例，这时点启动正好撞上它）。
 */
export function savesBusy(state: LauncherState, inst: InstanceSummary): boolean {
  return inst.activity === "backing_up" || savesTask(state, inst.id);
}

/** 存档正被备份、恢复或导出的实例 id，按实例列表的顺序。只随实例列表与任务的增减变，按 shallowArrayEqual 订阅。 */
export function savesBusyIds(state: LauncherState): string[] {
  return state.instances.filter((inst) => savesBusy(state, inst)).map((inst) => inst.id);
}

/**
 * 这个实例有勾了存档的导出整合包任务在排队或进行中：导出会把整份存档读进包里，后端在它读完前拒绝恢复存档
 * （恢复要替换存档）；只读存档的备份与导出存档不受影响。只随任务的增减变。
 */
export function savesExported(state: LauncherState, instanceId: string): boolean {
  return state.tasks.some((task) => {
    if (!isActiveTask(task) || task.instanceId !== instanceId || task.spec.command !== "export_modpack") return false;
    const options = task.spec.args.options;
    if (typeof options !== "object" || options === null || !("extras" in options) || !Array.isArray(options.extras)) {
      throw new Error(`任务 ${task.title} 的参数 options.extras 应为数组`);
    }
    return options.extras.includes("saves");
  });
}

export function queuePosition(state: LauncherState, taskId: string): number | null {
  return taskQueuePosition(state.tasks, taskId);
}

/**
 * 侧栏固定的实例，按固定顺序。固定列表与实例列表来自两条命令、分别刷新：删除或改名后两者之间有一拍不同步，
 * 这一拍里指向已不在列表中的实例的固定项不画（后端返回的固定列表本身不含已删除的实例）。
 */
export function pinnedInstances(state: LauncherState): InstanceSummary[] {
  return state.sidebarPins.flatMap((id) => {
    const inst = findInstance(state, id);
    return inst === undefined ? [] : [inst];
  });
}

/** 还能再固定一个（已固定的取消固定不受此限）。 */
export function canPinMore(state: LauncherState): boolean {
  return state.sidebarPins.length < SIDEBAR_PIN_LIMIT;
}

/**
 * 已有外置登录账户用过的验证服务器：按 API 根地址去重，最近添加的账户在前，最多 USED_AUTH_SERVERS_LIMIT 个。
 * except 里的地址（已经有固定快捷项的）不列。
 */
export function usedAuthServers(state: LauncherState, except: readonly string[]): { serverUrl: string; serverName: string }[] {
  const seen = new Set<string>(except);
  const servers: { serverUrl: string; serverName: string }[] = [];
  for (const account of [...state.accounts].sort((a, b) => b.addedAt - a.addedAt)) {
    if (account.kind !== "authlib") continue;
    if (account.serverUrl === null || account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少验证服务器`);
    if (seen.has(account.serverUrl)) continue;
    seen.add(account.serverUrl);
    servers.push({ serverUrl: account.serverUrl, serverName: account.authServer });
  }
  return servers.slice(0, USED_AUTH_SERVERS_LIMIT);
}

/**
 * 有活动会话、排队或进行中的任务、或自动备份在跑时，关闭窗口要先确认。
 * sessions 是加载或运行中的局数，停着的结束态不算：确认框要写清有几个游戏会继续运行。
 * 自动备份是后端在游戏退出后直接跑的，不在任务表里，只能看实例报的 backing_up；手动备份也报它，已经算在任务里，不重复数。
 * downloads 是 tasks 里下载类的个数，本地打包与备份不能说成下载；paused 是其中暂停着的个数。
 */
export function closeNeedsConfirm(state: LauncherState): { sessions: number; tasks: number; downloads: number; paused: number; backups: number } {
  const tasks = activeTasks(state);
  const backups = state.instances.filter((inst) => inst.activity === "backing_up" && !tasks.some((t) => t.instanceId === inst.id)).length;
  const paused = tasks.filter((t) => t.status === "paused").length;
  return { sessions: activeSessions(state).length, tasks: tasks.length, downloads: activeDownloads(state), paused, backups };
}
