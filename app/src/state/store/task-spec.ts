import { MODPACK_SYNC_COPY } from "../../copy/modpack-sync";
import type { InstanceSummary } from "../../domain/adapt";
import { lastSegment } from "../../domain/paths";
import { thirdPartyPlain } from "../../domain/third-party-text";
import type { LoaderKind, Platform, Task, TaskError } from "../../domain/types";
import type { InstallableResourceType } from "../../ipc/discover";
import * as instancesIpc from "../../ipc/instances";
import type * as launchIpc from "../../ipc/launch";
import { blockedFilesOf } from "../../ipc/modpack";
import * as modpackSyncIpc from "../../ipc/modpack-sync";
import { ADOPT_MODPACK_FILES_COMMAND, FINISH_MODPACK_UPDATE_COMMAND, ROLLBACK_MODPACK_COMMAND, UPDATE_MODPACK_COMMAND } from "../../ipc/modpack-sync";
import type * as modsIpc from "../../ipc/mods";
import { errorRecord } from "../errors";
import {
  CLONE_TASK_COMMAND,
  COPY_WORLDS_COMMAND,
  EXPORT_WORLD_BACKUP_COMMAND,
  IMPORT_WORLDS_COMMAND,
  MODPACK_SYNC_COMMANDS,
  modpackTaskOp,
  MOVE_TASK_COMMAND,
  SAVE_RESOURCE_COMMAND,
  SUBSCRIBE_SIGNED_COMMAND,
  SWITCH_ISOLATION_COMMAND,
  UPDATE_JAVA_COMMAND,
  UPGRADE_TASK_COMMAND,
  WORLD_TASK_COMMANDS,
  type ModpackTaskOp,
} from "../tasks";
import { wordedMoveBlocker } from "../worded-reasons";
import type { StarterPick, UpgradePlan } from "./types";

/**
 * 整合包任务做的是哪件事，决定完成通知的说法：界面上的几种（见 tasks 的 modpackTaskOp）之外，改用配置另记 adopt。adopt_revert 是
 * 回到一次中断的改用配置之前，resolve 是不知道中断的是哪种操作时的收尾。
 */
export type ModpackSyncOp = ModpackTaskOp | "adopt";

/** 入队时记下的、完成落地要用的上下文。任务日志不保存它：重启后恢复的任务按命令参数推出能推出的部分。 */
export type TaskMeta =
  | {
      type: "create";
      name: string;
      mcVersion: string;
      loader: LoaderKind;
      loaderVersion: string | null;
      /** 一起安装的 OptiFine 版本号（`HD_U_I6` 这样的写法），没装为 null；重启后恢复的新建任务从参数里的 optifine 读回。 */
      optifine: string | null;
      cover: string | null;
      /**
       * 入队时侧栏还有空位：安装期间占位项就显示在侧栏末尾（带安装进度）。实例目录装好之前后端不认这个 id，
       * 所以安装期间只在派生状态里固定，装好后再写进侧栏固定列表。
       */
      autoPin: boolean;
      /** 就绪后接着装的开局 Mod；重启后恢复的新建任务从参数里的 starterMods 读回。 */
      starter: StarterPick[];
    }
  | {
      type: "modpack";
      name: string;
      cover: string | null;
      modCount: number | null;
      mcVersion: string | null;
      loader: LoaderKind;
      loaderVersion: string | null;
      /**
       * 与新建的同名字段同一个规则。导入还多一层：半成品目录建好后后端认这个名字，可导入失败或取消时后端会把目录删掉，
       * 这期间写进固定列表就留下一条指向不存在实例的固定，所以同样只在派生状态里固定，装好后再写。
       */
      autoPin: boolean;
      /** 平台工程链接导入完成后提示确认开启自动跟随；其余为 null。 */
      followAfter?: "auto" | null;
    }
  /** starter：失败的新建改排补全时接过来的开局 Mod，补全好了照样接着装，重启后从参数读回；别的补全为空。 */
  | { type: "repair"; launchAfter: boolean; starter: StarterPick[] }
  /** pinFor：下载完把这个实例的 Java 固定为新装的运行时（崩溃诊断「下载 Java N」）。 */
  | { type: "java"; major: number; launchAfter: string | null; pinFor: string | null }
  /** auto：后台自动更新排的；已是最新版本时不发通知（只有后台检查与这一次取清单的来源不同时才会这样，每一轮都发就成了打扰）。 */
  | { type: "java_update"; major: number; auto: boolean }
  | { type: "mods"; instanceId: string; name: string; dependencies: number }
  /** 新实例的开局 Mod：一个组合任务装好勾选的几个。 */
  | { type: "starter"; instanceId: string; count: number }
  /** Mod 页的「安装缺少的前置」：对 count 个缺前置的 Mod 各重装一次当前版本，只补它们缺的前置。 */
  | { type: "dep_repair"; instanceId: string; count: number }
  /** worldName：数据包装进的存档在游戏里显示的名字，任务详情与完成通知写它；其余资源为 null。 */
  | { type: "resource"; instanceId: string; resourceType: InstallableResourceType; name: string; worldName: string | null }
  /** 另存到文件夹：不挂在实例上，完成通知写落盘的文件名，用不着入队时的上下文。 */
  | { type: "saved" }
  | { type: "update"; instanceId: string; name: string }
  /**
   * Mod 页「更换版本…」：与更新同一条命令。version 是换上的版本号、versionId 是它的平台版本 id；offerLock 为换上的比平台上
   * 较新的版本旧、又没设更新检查，完成通知带「锁定此版本」。重启后恢复的任务推不出这些，按没有上下文处理。
   */
  | { type: "switch"; instanceId: string; name: string; version: string; versionId: string; offerLock: boolean }
  | { type: "updates"; instanceId: string }
  /** 备份、导出、恢复存档。world 是存档文件夹名，name 是任务标题与通知里写的存档名。 */
  | { type: "world"; instanceId: string; world: string; name: string; op: "backup" | "restore" | "export" }
  /**
   * 导入、复制存档，以及切换版本隔离时把存档复制到新位置（isolate，names 可以为空）。names 是任务标题与通知里写的
   * 存档名；target 是存档落进的实例：导入与切换隔离就是 instanceId，复制可以是别的实例。
   */
  | { type: "worlds"; instanceId: string; target: string; names: string[]; op: "import" | "copy" | "isolate" }
  /** 导出一份已有的存档备份：name 是完成通知里写的存档名。不改实例，来源实例可能已删除，不记它。 */
  | { type: "world_backup_export"; name: string }
  /** name：整合包名称（完成通知用），与命令参数 options.name 相同。 */
  | { type: "export"; name: string }
  /** 移到别的游戏目录。目标名与路径以命令的返回为准，这里只记挂在哪个实例上。 */
  | { type: "move"; instanceId: string }
  /**
   * 整合包的就地更新、回滚、中断后的收尾与改用整合包的配置。与导入同属 modpack 类别，但不是新建：不生占位实例，实例页也不换成
   * 安装视图。op 由命令与参数推出（见 tasks 的 modpackTaskOp，改用配置另记 adopt，回到一次中断的改用配置之前记 adopt_revert），
   * 决定完成通知的说法。
   * launchAfter：启动前自动对齐或回滚触发的任务，落地后以本地模式再核对一次并带着同一份直达目标启动。
   */
  | {
      type: "modpack_update";
      instanceId: string;
      op: ModpackSyncOp;
      launchAfter?: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean };
    }
  /** 复制实例：instanceId 是源实例，newName 是新实例的名字。 */
  | { type: "clone"; instanceId: string; newName: string }
  /** 升级游戏版本：升级的目标（完成通知以后端返回的实际版本为准）。 */
  | { type: "upgrade"; instanceId: string; mcVersion: string; loader: LoaderKind; loaderVersion: string | null };

/**
 * 跑 Forge 系安装器时缺 Java 由后端自己下载，这些任务不管成败都可能多出一个运行时。整合包更新换了加载器版本时同样要跑安装器；
 * 回滚与中断后的收尾只换回文件，不装加载器。
 */
export const MAY_DOWNLOAD_JAVA = new Set(["install_version", "install_modpack", "repair_instance", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND, UPDATE_MODPACK_COMMAND, UPGRADE_TASK_COMMAND]);

/** 任务日志里允许重放的命令：防止损坏的日志让前端调用任意命令。install_mods 与 update_mods 是前端的组合任务。 */
export const TASK_COMMANDS = new Set([
  "install_version",
  "install_modpack",
  "repair_instance",
  ...MODPACK_SYNC_COMMANDS,
  "install_java",
  UPDATE_JAVA_COMMAND,
  "install_mod",
  "install_mods",
  "install_resource",
  SAVE_RESOURCE_COMMAND,
  "update_mod",
  "update_mods",
  ...WORLD_TASK_COMMANDS,
  EXPORT_WORLD_BACKUP_COMMAND,
  "export_modpack",
  MOVE_TASK_COMMAND,
  "import_foreign_instance",
  SUBSCRIBE_SIGNED_COMMAND,
  CLONE_TASK_COMMAND,
  UPGRADE_TASK_COMMAND,
]);

/** 前端的组合任务：逐项调后端命令，中途失败或取消时前面几项已经落盘。 */
export const COMPOSITE_TASKS = new Set(["install_mods", "update_mods"]);
/** 运行期间占着继承链上基底版本的任务命令。整合包的更新、回滚与收尾连同目标的原版与加载器版本目录一起占住。 */
export const BASE_HOLDING_COMMANDS: ReadonlySet<string> = new Set(["repair_instance", "install_modpack", "import_foreign_instance", SUBSCRIBE_SIGNED_COMMAND, ...MODPACK_SYNC_COMMANDS]);

/**
 * 任务失败记录：需要手动下载的文件清单随记录进任务日志，失败态据此列出清单、重新检查后重试；移动被拦下时拦着它的那一项
 * 也随记录存下，失败原因按它的种类写。
 */
export function failureRecord(error: unknown): TaskError {
  const record = errorRecord(error);
  const blocked = blockedFilesOf(error);
  const blocker = instancesIpc.moveBlockerOf(error);
  return { ...record, ...(blocked === null ? {} : { blocked_files: blocked }), ...(blocker === null ? {} : { move_blocker: wordedMoveBlocker(blocker) }) };
}

/** 组合任务的各项（装 Mod、更新 Mod）都按发起时的游戏目录核对，commandGameDir 不会给它们 null；给了就是那张表漏了它们。 */
export function requiredGameDir(gameDir: string | null, command: string): string {
  if (gameDir === null) throw new Error(`组合任务 ${command} 没有带发起时的游戏目录`);
  return gameDir;
}

export function strArg(args: Record<string, unknown>, key: string, command: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`任务 ${command} 的参数 ${key} 应为字符串`);
  return value;
}

function strListArg(args: Record<string, unknown>, key: string, command: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.length === 0 || value.some((v) => typeof v !== "string")) throw new Error(`任务 ${command} 的参数 ${key} 应为非空的字符串数组`);
  return value as string[];
}

function nullableStrArg(args: Record<string, unknown>, key: string, command: string): string | null {
  const value = args[key];
  if (value !== null && typeof value !== "string") throw new Error(`任务 ${command} 的参数 ${key} 应为字符串或 null`);
  return value;
}

/**
 * 后端原样下发的加载器键（命令参数、未完成标记里记下的安装内容）这一版认不认得；null 是原版。类型上只有这几种，盘上的标记却可能是
 * 新版写下的（降级后读到），渲染期的派生不能为它抛错，要先问这一句。
 */
export function isKnownLoaderKey(value: string | null): value is Exclude<LoaderKind, "vanilla"> | null {
  return value === null || value === "fabric" || value === "quilt" || value === "forge" || value === "neoforge";
}

export function loaderOfArg(value: string | null): LoaderKind {
  if (!isKnownLoaderKey(value)) throw new Error(`未知的加载器：${value}`);
  return value === null ? "vanilla" : value;
}

/** 整合包版本号在任务详情与通知里的写法：第三方文字先过滤；导入时不知道（null）写「版本未知」。 */
export function packVersion(versionNumber: string | null): string {
  return versionNumber === null ? MODPACK_SYNC_COPY.versionUnknown : thirdPartyPlain(versionNumber, "version");
}

/**
 * 这次升级是给原版实例装上加载器、游戏版本不变：任务行与开工通知按这件事说。在副本上装也算，副本复制出来与原实例一样是
 * 原版，完成通知按升级结果判断，本来就说成安装了加载器。
 */
export function addsLoader(inst: Pick<InstanceSummary, "loader" | "mcVersion">, plan: UpgradePlan): boolean {
  return inst.loader === "vanilla" && plan.target.loader !== null && plan.target.mc_version === inst.mcVersion;
}

/**
 * 升级任务是不是在给原版实例装加载器。入队时把这件事记在命令参数的 addLoader 里（见 upgradeInstance）：命令参数里没有
 * 升级前的加载器，实例摘要在任务做完、落地重扫回来之前就可能已是新的加载器，事后推不出来。参数随任务日志保存，重启后照样认得出。
 */
export function addsLoaderTask(task: Pick<Task, "spec">): boolean {
  return task.spec.command === UPGRADE_TASK_COMMAND && task.spec.args.addLoader === true;
}

/** 重启后恢复的任务没有入队时的上下文，按命令参数推出能推出的部分。 */
export function metaFromSpec(task: Task): TaskMeta | null {
  const { command, args } = task.spec;
  switch (command) {
    case "install_version":
      return {
        type: "create",
        name: strArg(args, "targetName", command),
        mcVersion: strArg(args, "id", command),
        loader: loaderOfArg(nullableStrArg(args, "loader", command)),
        loaderVersion: nullableStrArg(args, "loaderVersion", command),
        // 不装 OptiFine 时入队不写这个键
        optifine: "optifine" in args ? nullableStrArg(args, "optifine", command) : null,
        cover: null,
        // 重启后恢复的新建任务不知道当时侧栏的余量：按「有空位就固定」处理
        autoPin: true,
        starter: starterPicksArg(args, command),
      };
    case "install_modpack":
      // 与新建同理，按「有空位就固定」处理
      return { type: "modpack", name: strArg(args, "name", command), cover: null, modCount: null, mcVersion: null, loader: "vanilla", loaderVersion: null, autoPin: true };
    case "repair_instance":
      return { type: "repair", launchAfter: false, starter: starterPicksArg(args, command) };
    case "install_java": {
      const major = args.requiredMajor;
      if (typeof major !== "number") throw new Error("任务 install_java 缺少 requiredMajor");
      return { type: "java", major, launchAfter: null, pinFor: null };
    }
    case UPDATE_JAVA_COMMAND: {
      const major = args.requiredMajor;
      if (typeof major !== "number") throw new Error(`任务 ${UPDATE_JAVA_COMMAND} 缺少 requiredMajor`);
      return { type: "java_update", major, auto: false };
    }
    case "install_mods": {
      const items = modItems(args);
      if (args.starter === true) return { type: "starter", instanceId: strArg(args, "versionId", command), count: items.length };
      if (args.depRepair === true) return { type: "dep_repair", instanceId: strArg(args, "versionId", command), count: items.length };
      return { type: "mods", instanceId: strArg(args, "versionId", command), name: items[0].title, dependencies: items.length - 1 };
    }
    case "update_mods":
      return { type: "updates", instanceId: strArg(args, "versionId", command) };
    case SAVE_RESOURCE_COMMAND:
      return { type: "saved" };
    // 任务日志只记了文件夹名，恢复出来的任务按文件夹名称呼存档
    case "backup_world":
    case "export_world":
    case "restore_world_backup": {
      const world = strArg(args, "world", command);
      const op = command === "backup_world" ? "backup" : command === "export_world" ? "export" : "restore";
      return { type: "world", instanceId: strArg(args, "id", command), world, name: world, op };
    }
    case EXPORT_WORLD_BACKUP_COMMAND:
      return { type: "world_backup_export", name: strArg(args, "world", command) };
    // 同样只记了位置：复制的按文件夹名称呼，导入的按来源里那一层的文件夹名（存档就是来源本身时按来源的名字）
    case IMPORT_WORLDS_COMMAND: {
      const id = strArg(args, "id", command);
      const source = strArg(args, "source", command);
      return { type: "worlds", instanceId: id, target: id, names: strListArg(args, "worlds", command).map((path) => lastSegment(path === "" ? source : path)), op: "import" };
    }
    case COPY_WORLDS_COMMAND:
      return { type: "worlds", instanceId: strArg(args, "id", command), target: strArg(args, "target", command), names: strListArg(args, "worlds", command), op: "copy" };
    case SWITCH_ISOLATION_COMMAND: {
      const id = strArg(args, "id", command);
      const picked = args.worlds;
      if (!Array.isArray(picked) || picked.some((w) => typeof w !== "string")) throw new Error(`任务 ${command} 的参数 worlds 应为字符串数组`);
      return { type: "worlds", instanceId: id, target: id, names: picked as string[], op: "isolate" };
    }
    case "export_modpack": {
      const options = args.options;
      if (typeof options !== "object" || options === null) throw new Error("任务 export_modpack 缺少 options");
      return { type: "export", name: strArg(options as Record<string, unknown>, "name", command) };
    }
    case MOVE_TASK_COMMAND:
      return { type: "move", instanceId: strArg(args, "id", command) };
    // 不能落进导入整合包那一支：那一支推出的是新建的上下文，会生出占位实例
    case UPDATE_MODPACK_COMMAND:
    case ROLLBACK_MODPACK_COMMAND:
    case FINISH_MODPACK_UPDATE_COMMAND: {
      const op = modpackTaskOp(task);
      if (op === null) throw new Error(`任务 ${command} 推不出整合包操作的方向`);
      // 收尾的参数记着中断的是哪种操作：改用配置的收尾按改用配置说。较早写入任务日志的记录没有这一项，按方向说
      if (command === FINISH_MODPACK_UPDATE_COMMAND && pendingKindArg(args, command) === "adopt") {
        return { type: "modpack_update", instanceId: strArg(args, "id", command), op: op === "update" ? "adopt" : "adopt_revert" };
      }
      return { type: "modpack_update", instanceId: strArg(args, "id", command), op };
    }
    case ADOPT_MODPACK_FILES_COMMAND:
      return { type: "modpack_update", instanceId: strArg(args, "id", command), op: "adopt" };
    case "import_foreign_instance":
    case SUBSCRIBE_SIGNED_COMMAND:
      // 与导入整合包同形：重启后不知道当时侧栏的余量，按「有空位就固定」处理
      return { type: "modpack", name: strArg(args, "name", command), cover: null, modCount: null, mcVersion: null, loader: "vanilla", loaderVersion: null, autoPin: true };
    case CLONE_TASK_COMMAND:
      return { type: "clone", instanceId: strArg(args, "id", command), newName: strArg(args, "newName", command) };
    case UPGRADE_TASK_COMMAND: {
      const target = args.target;
      if (typeof target !== "object" || target === null) throw new Error("任务 upgrade_instance 缺少 target");
      const t = target as Record<string, unknown>;
      return {
        type: "upgrade",
        instanceId: strArg(args, "id", command),
        mcVersion: strArg(t, "mc_version", command),
        loader: loaderOfArg(nullableStrArg(t, "loader", command)),
        loaderVersion: nullableStrArg(t, "loader_version", command),
      };
    }
    default:
      return null;
  }
}

/** 收尾任务参数里中断的操作种类。较早写入任务日志的记录没有这个键，为 null。 */
function pendingKindArg(args: Record<string, unknown>, command: string): modpackSyncIpc.PendingApplyDto["kind"] | null {
  if (!("pendingKind" in args)) return null;
  const kind = args.pendingKind;
  const known: readonly unknown[] = modpackSyncIpc.PENDING_KINDS;
  if (!known.includes(kind)) throw new Error(`任务 ${command} 的 pendingKind 不认识：${JSON.stringify(kind)}`);
  return kind as modpackSyncIpc.PendingApplyDto["kind"];
}

interface ModItem {
  platform: Platform;
  projectId: string;
  modVersionId: string;
  title: string;
  /** 平台声明的文件大小（组合任务的进度按它折算）；平台没声明、或较早写入任务日志的记录没有这一项时为 null。 */
  fileSize: number | null;
  /** 随计划带进来的前置：实例里已有同一个 Mod 时不动它。较早写入任务日志的记录没有这一项，按点名安装处理。 */
  asDependency: boolean;
}

/** 组合任务一项的声明大小。较早写入任务日志的记录没有这个键，与平台没声明大小同样按 null 处理。 */
function fileSizeArg(r: Record<string, unknown>, command: string): number | null {
  if (!("fileSize" in r) || r.fileSize === null) return null;
  const size = r.fileSize;
  if (typeof size !== "number" || !Number.isFinite(size) || size < 0) throw new Error(`任务 ${command} 的 fileSize 应为非负数或 null：${String(size)}`);
  return size;
}

export function modItems(args: Record<string, unknown>): ModItem[] {
  const raw = args.items;
  if (!Array.isArray(raw) || raw.length === 0) throw new Error("组合任务 install_mods 缺少 items");
  return raw.map((item: unknown, i) => {
    const r = item as Record<string, unknown>;
    if (typeof r !== "object" || r === null) throw new Error(`install_mods 第 ${i} 项不是对象`);
    const platform = r.platform;
    if (platform !== "modrinth" && platform !== "curseforge") throw new Error(`install_mods 第 ${i} 项平台不对：${String(platform)}`);
    return {
      platform,
      projectId: strArg(r, "projectId", "install_mods"),
      modVersionId: strArg(r, "modVersionId", "install_mods"),
      title: strArg(r, "title", "install_mods"),
      fileSize: fileSizeArg(r, "install_mods"),
      asDependency: r.asDependency === true,
    };
  });
}

/**
 * 新建与补全任务参数里的 starterMods：勾选的开局 Mod 跟着参数写进任务表，重启后恢复的任务据此仍会在就绪后接着装。
 * 调后端命令时去掉这个键；没勾开局 Mod 时不写这个键，较早写下的记录也没有，都按空列表处理。
 */
export function starterArgs(starter: readonly StarterPick[]): { starterMods?: StarterPick[] } {
  return starter.length === 0 ? {} : { starterMods: starter.map((pick) => ({ projectId: pick.projectId, modVersionId: pick.modVersionId, title: pick.title, fileSize: pick.fileSize })) };
}

function starterPicksArg(args: Record<string, unknown>, command: string): StarterPick[] {
  if (!("starterMods" in args)) return [];
  const raw = args.starterMods;
  if (!Array.isArray(raw)) throw new Error(`任务 ${command} 的 starterMods 应为数组：${String(raw)}`);
  return raw.map((item: unknown, i) => {
    if (typeof item !== "object" || item === null) throw new Error(`任务 ${command} 的 starterMods 第 ${i} 项不是对象`);
    const r = item as Record<string, unknown>;
    return { projectId: strArg(r, "projectId", command), modVersionId: strArg(r, "modVersionId", command), title: strArg(r, "title", command), fileSize: fileSizeArg(r, command) };
  });
}

export interface UpdateItem {
  fileName: string;
  platform: Platform;
  projectId: string;
  modVersionId: string;
  /** Mod 名（完成通知用）；较早写入任务日志的记录没有这一项，为 null。 */
  title: string | null;
  /** 新版本的声明大小，含义同 ModItem.fileSize。 */
  fileSize: number | null;
  /** 入队时装着的版本；较早写入任务日志的记录没有这一项，为 null。 */
  fromVersionId: string | null;
}

export function updateItems(args: Record<string, unknown>): UpdateItem[] {
  const raw = args.items;
  if (!Array.isArray(raw) || raw.length === 0) throw new Error("组合任务 update_mods 缺少 items");
  return raw.map((item: unknown, i) => {
    const r = item as Record<string, unknown>;
    if (typeof r !== "object" || r === null) throw new Error(`update_mods 第 ${i} 项不是对象`);
    const platform = r.platform;
    if (platform !== "modrinth" && platform !== "curseforge") throw new Error(`update_mods 第 ${i} 项平台不对：${String(platform)}`);
    return {
      fileName: strArg(r, "fileName", "update_mods"),
      platform,
      projectId: strArg(r, "projectId", "update_mods"),
      modVersionId: strArg(r, "modVersionId", "update_mods"),
      title: "title" in r ? strArg(r, "title", "update_mods") : null,
      fileSize: fileSizeArg(r, "update_mods"),
      fromVersionId: "fromVersionId" in r ? strArg(r, "fromVersionId", "update_mods") : null,
    };
  });
}

/** 「全部更新」这一次尝试实际换掉的 Mod（重试时只含这一次换的）与它们没有照办的前置。 */
export interface UpdatesOutcome {
  updated: UpdateItem[];
  skipped: modsIpc.SkipNoteDto[];
}

/** 组合安装任务里各项没有照办的前置；kept 是实例里已有同一个 Mod、因此没装的项数。 */
export interface InstallsOutcome {
  skipped: modsIpc.SkipNoteDto[];
  kept: number;
}
