// 从其他启动器导入实例、读取其他启动器版本设置的假后端。浏览器里没有别的启动器的文件，来源与版本设置都是写死的夹具：
// 默认位置扫到三个来源（prism 两个实例、两条读不出，其中一条是借 Fabric 组件的 Legacy Fabric；modrinth_app 一个实例；
// 官方启动器三个安装配置、一条读不出，其中两个共用 .minecraft）；用户选的文件夹以 \empty 结尾时认不出，是当前或已添加的游戏目录时
// 按落樱自己的游戏目录拒绝，以 \.minecraft 结尾时按其他启动器的游戏目录拒绝，其余一律当作一个实例文件夹（路径里带 curseforge、
// multimc 字样的按那个来源认，别的按 prism），
// 选的正好是夹具的根目录时回夹具本身。导入是长任务：校验参数、核对游戏目录、占住实例名与原版、按与后端同一张步骤表报步骤与假进度，
// 成功后新实例进入实例 mock，再按映射结果写实例设置（隔离一律开启）。写设置要以「改动」占住实例，与导入期间的「安装」
// 互斥，所以放在导入的占用放开之后。
// 版本设置文件默认放在当前游戏目录的前两个实例里（来源依次为 pcl、hmcl）；预览与写入都按后端的规则拿此刻的实例设置现算，
// 只写仍是默认值的项，写过一次再预览即为无需写入。

import type { InstallPhase } from "../../../domain/types";
import type { FailureReasonDto, ForeignInvalidReasonDto, IgnoredReasonDto, UnsupportedComponentDto } from "../../backend-reasons";
import { IpcError } from "../../errors";
import {
  FOREIGN_INSTANCE_INVALID,
  FOREIGN_INSTANCE_UNSUPPORTED,
  type ForeignImportOutcomeDto,
  type ForeignInstanceDto,
  type ForeignInstanceInvalidDetail,
  type ForeignInstanceRef,
  type ForeignInstanceUnsupportedDetail,
  type ForeignLauncher,
  type LauncherSettingsAppliedDto,
  type LauncherSettingsBrokenDto,
  type LauncherSettingsEntryDto,
  type MappedSettingsDto,
  type RawForeignImportPreview,
  type RawForeignSource,
  type RawLauncherSettingsPreview,
  type SettingField,
  type SettingsSource,
} from "../../foreign";
import { checkInstanceName, type InstanceSettingsDto, type NameRule } from "../../instances";
import type { PackLoader } from "../../modpack";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir, isKnownMockGameDirectory, mockGameDir, mockNewInstanceTemplate, samePath, tauriArgError } from "./config";
import { argReader, emitCoreEvent, runMockTask } from "./discover";
import {
  MOCK_INSTALL_STEPS,
  MOCK_STEP_MS,
  acquireMockInstanceWithBases,
  addMockInstance,
  handlers as instanceHandlers,
  mockInstanceIds,
  mockNameProblem,
  phase,
  withMockInstance,
  type MockInstanceHold,
} from "./instances";
import { isMockTaskCancelled } from "./tasks";

const MB = 1_048_576;
const PRISM_ROOT = "C:\\Users\\player\\AppData\\Roaming\\PrismLauncher";
const PRISM_INSTANCES = `${PRISM_ROOT}\\instances`;
const MODRINTH_ROOT = "C:\\Users\\player\\AppData\\Roaming\\ModrinthApp";
const OFFICIAL_ROOT = "C:\\Users\\player\\AppData\\Roaming\\.minecraft";

/** 文件夹形式的来源只有这三种；modrinth_app 的实例按设置目录与库里的 path 列指认。 */
type FolderLauncher = Extract<ForeignInstanceRef, { kind: "folder" }>["launcher"];
const FOLDER_LAUNCHERS: readonly FolderLauncher[] = ["prism", "multimc", "curseforge"];

/** 后端给的映射结果：不迁移的原因是种类加参数。 */
type RawMappedSettings = MappedSettingsDto<IgnoredReasonDto>;

/** 一个可导入的假实例：列表里的那一行，加上导入前确认要的复制量（其中存档占多少）、不复制的链接与映射结果。 */
interface MockForeignInstance {
  dto: ForeignInstanceDto<UnsupportedComponentDto>;
  files: number;
  bytes: number;
  saves: { files: number; bytes: number };
  links: string[];
  mapped: RawMappedSettings;
}

interface MockForeignSource {
  launcher: ForeignLauncher;
  root: string;
  instances: MockForeignInstance[];
  broken: RawForeignSource["broken"];
}

function noMapping(): RawMappedSettings {
  return { memory_mb: null, java: null, jvm_args: null, resolution: null, fullscreen: null, isolation: null, description: null, ignored: [] };
}

const SOURCES: readonly MockForeignSource[] = [
  {
    launcher: "prism",
    root: PRISM_ROOT,
    instances: [
      {
        dto: {
          source: { kind: "folder", launcher: "prism", dir: `${PRISM_INSTANCES}\\樱花小镇` },
          name: "樱花小镇",
          game_dir: `${PRISM_INSTANCES}\\樱花小镇\\minecraft`,
          minecraft: "1.21.1",
          loader: { kind: "fabric", version: "0.16.9" },
          unsupported: [],
          profile: null,
        },
        files: 1_284,
        bytes: 412 * MB,
        saves: { files: 312, bytes: 96 * MB },
        links: ["resourcepacks/共享资源包"],
        mapped: {
          ...noMapping(),
          // 来源写的是 4000，按 512 取整后为 4096
          memory_mb: 4096,
          jvm_args: "-XX:+UseG1GC -XX:MaxGCPauseMillis=50",
          description: "和朋友一起建的小镇",
          ignored: [{ key: "MinMemAlloc", reason: { kind: "max_memory_only" } }],
        },
      },
      {
        dto: {
          source: { kind: "folder", launcher: "prism", dir: `${PRISM_INSTANCES}\\机械动力` },
          name: "机械动力",
          game_dir: `${PRISM_INSTANCES}\\机械动力\\.minecraft`,
          minecraft: "1.20.1",
          loader: { kind: "forge", version: "47.3.0" },
          unsupported: [{ kind: "component", name: "OptiFine" }],
          profile: null,
        },
        files: 3_906,
        bytes: 1_236 * MB,
        saves: { files: 0, bytes: 0 },
        links: [],
        mapped: { ...noMapping(), ignored: [{ key: "LaunchMaximized", reason: { kind: "maximized_window" } }] },
      },
    ],
    broken: [
      {
        dir: `${PRISM_INSTANCES}\\旧版整合包`,
        reason: { kind: "foreign_invalid", path: `${PRISM_INSTANCES}\\旧版整合包\\mmc-pack.json`, reason: { kind: "pack_format" } },
        profile: null,
      },
      {
        // 中间映射的补丁换成了 Legacy Fabric 的库：落樱装不了，不按 Fabric 导入
        dir: `${PRISM_INSTANCES}\\怀旧服 1.8.9`,
        reason: { kind: "foreign_unsupported", dir: `${PRISM_INSTANCES}\\怀旧服 1.8.9`, reason: { kind: "prism_loader", name: "Legacy Fabric" } },
        profile: null,
      },
    ],
  },
  {
    launcher: "modrinth_app",
    root: MODRINTH_ROOT,
    instances: [
      {
        dto: {
          source: { kind: "modrinth_app", data_dir: MODRINTH_ROOT, profile: "科技生存" },
          name: "科技生存",
          game_dir: `${MODRINTH_ROOT}\\profiles\\科技生存`,
          minecraft: "1.21.1",
          loader: { kind: "neoforge", version: "21.1.77" },
          unsupported: [],
          profile: null,
        },
        files: 2_517,
        bytes: 860 * MB,
        saves: { files: 410, bytes: 152 * MB },
        links: [],
        mapped: {
          ...noMapping(),
          memory_mb: 8192,
          resolution: { width: 1600, height: 900 },
          ignored: [{ key: "custom_env_vars", reason: { kind: "enter_manually" } }],
        },
      },
    ],
    broken: [],
  },
  {
    launcher: "official",
    root: OFFICIAL_ROOT,
    instances: [
      {
        // 官方启动器默认的「最新版本」：名字为空，用 .minecraft 本身，最近玩过
        dto: {
          source: { kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile: "8c4a1e5f0b6d4c2a9e7f3b1d5a6c8e0f" },
          name: "",
          game_dir: OFFICIAL_ROOT,
          minecraft: "1.21.4",
          loader: null,
          unsupported: [],
          profile: { kind: "latest_release", last_used: "2026-12-10T12:00:00.000Z" },
        },
        files: 486,
        bytes: 238 * MB,
        saves: { files: 402, bytes: 205 * MB },
        links: [],
        mapped: noMapping(),
      },
      {
        // Fabric 安装器加的配置：也用 .minecraft，与上面那个共用存档
        dto: {
          source: { kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile: "fabric-loader-1.21.1" },
          name: "fabric-loader-1.21.1",
          game_dir: OFFICIAL_ROOT,
          minecraft: "1.21.1",
          loader: { kind: "fabric", version: "0.16.9" },
          unsupported: [],
          profile: { kind: "custom", last_used: "2026-11-20T08:00:00.000Z" },
        },
        files: 512,
        bytes: 252 * MB,
        saves: { files: 402, bytes: 205 * MB },
        links: [],
        mapped: { ...noMapping(), jvm_args: "-Xmx4G -XX:+UseG1GC" },
      },
      {
        // 手建的配置：另设游戏文件夹、Java 与窗口大小
        dto: {
          source: { kind: "official", data_dir: OFFICIAL_ROOT, file: "standard", profile: "c0ffee00c0ffee00c0ffee00c0ffee00" },
          name: "生存服务器",
          game_dir: "D:\\Games\\生存服务器",
          minecraft: "1.20.1",
          loader: { kind: "forge", version: "47.3.0" },
          unsupported: [],
          profile: { kind: "custom", last_used: "2026-12-01T08:00:00.000Z" },
        },
        files: 1_906,
        bytes: 734 * MB,
        saves: { files: 288, bytes: 120 * MB },
        links: [],
        mapped: { ...noMapping(), java: "C:\\Program Files\\Java\\jdk-17\\bin\\javaw.exe", jvm_args: "-Xmx6G", resolution: { width: 1600, height: 900 } },
      },
    ],
    broken: [
      {
        dir: OFFICIAL_ROOT,
        reason: { kind: "foreign_unsupported", dir: `${OFFICIAL_ROOT}\\versions\\mixed`, reason: { kind: "several_loaders", names: ["Fabric", "Quilt"] } },
        profile: { id: "mixed", name: "混合加载器", kind: "custom" },
      },
    ],
  },
];

/** 当前游戏目录里一个实例在其他启动器中的版本设置文件：读得出时给映射结果，读不出时给文件路径与原因。 */
export type MockLauncherSettingsFile =
  | { kind: "readable"; id: string; source: SettingsSource; mapped: RawMappedSettings }
  | { kind: "unreadable"; id: string; path: string; reason: ForeignInvalidReasonDto };

const PCL_SETTINGS: RawMappedSettings = {
  ...noMapping(),
  memory_mb: 4096,
  jvm_args: "-XX:+UseG1GC",
  isolation: "disabled",
  ignored: [{ key: "VersionAdvanceGame", reason: { kind: "no_counterpart" } }],
};

const HMCL_SETTINGS: RawMappedSettings = {
  ...noMapping(),
  memory_mb: 4096,
  java: "C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe",
  resolution: { width: 1600, height: 900 },
  isolation: "enabled",
  ignored: [{ key: "minecraftArgs", reason: { kind: "no_counterpart" } }],
};

/** 测试换上的版本设置文件；null 为种子：当前游戏目录前两个实例各一份，来源依次为 pcl、hmcl。 */
let launcherFilesOverride: readonly MockLauncherSettingsFile[] | null = null;

/** 测试辅助：整份换掉当前游戏目录里的版本设置文件；null 恢复为种子。 */
export function seedMockLauncherSettings(files: readonly MockLauncherSettingsFile[] | null): void {
  launcherFilesOverride = files;
}

export function reset(): void {
  launcherFilesOverride = null;
}

function launcherFiles(): readonly MockLauncherSettingsFile[] {
  if (launcherFilesOverride !== null) return launcherFilesOverride;
  const seeds: readonly { source: SettingsSource; mapped: RawMappedSettings }[] = [
    { source: "pcl", mapped: PCL_SETTINGS },
    { source: "hmcl", mapped: HMCL_SETTINGS },
  ];
  return mockInstanceIds()
    .slice(0, seeds.length)
    .map((id, i): MockLauncherSettingsFile => ({ kind: "readable", id, ...seeds[i] }));
}

// ---------------------------------------------------------------- 参数

function invalidArgument(field: string, message: string): IpcError {
  return new IpcError("invalid_argument", message, { field });
}

/** 去掉首尾空白后非空、是绝对路径，与命令层的校验一致；返回去掉空白后的路径。 */
function absolutePath(field: string, raw: string): string {
  const path = raw.trim();
  if (path === "") throw invalidArgument(field, `${field} 不能为空`);
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) throw invalidArgument(field, `${field} 必须是绝对路径：${path}`);
  return path;
}

/** 与后端 is_safe_file_name 一致：单个文件名，不含路径分隔符、冒号与控制字符，不以空格或点结尾。 */
function isSafeFileName(name: string): boolean {
  return name !== "" && name !== "." && name !== ".." && !/[ .]$/.test(name) && !/[\\/:\p{Cc}]/u.test(name);
}

/** source 的形状由 serde 反序列化（按 kind 分支）：认不出来是 Tauri 的参数错误；形状对了再按命令层的规则校验取值。 */
function parseRef(cmd: string, raw: unknown): ForeignInstanceRef {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw tauriArgError(cmd, "source", "expected internally tagged enum ForeignInstanceRefArg");
  const record = raw as Record<string, unknown>;
  const text = (key: string): string => {
    const value = record[key];
    if (typeof value !== "string") throw tauriArgError(cmd, "source", `missing or invalid field \`${key}\``);
    return value;
  };
  if (record.kind === "folder") {
    const rawLauncher = text("launcher");
    const rawDir = text("dir");
    const launcher = FOLDER_LAUNCHERS.find((l) => l === rawLauncher);
    if (launcher === undefined) throw invalidArgument("launcher", `未知启动器 ${rawLauncher}（支持 prism/multimc/curseforge）`);
    return { kind: "folder", launcher, dir: absolutePath("dir", rawDir) };
  }
  if (record.kind === "modrinth_app") {
    const rawDataDir = text("data_dir");
    const profile = text("profile");
    const dataDir = absolutePath("data_dir", rawDataDir);
    if (!isSafeFileName(profile)) throw invalidArgument("profile", `profile 不是单个文件夹名：${profile}`);
    return { kind: "modrinth_app", data_dir: dataDir, profile };
  }
  if (record.kind === "official") {
    const dataDir = absolutePath("data_dir", text("data_dir"));
    const file = text("file");
    const profile = text("profile");
    if (file !== "standard" && file !== "microsoft_store") throw invalidArgument("file", `未知的配置文件：${file}`);
    if (profile === "") throw invalidArgument("profile", "profile 不能为空");
    return { kind: "official", data_dir: dataDir, file, profile };
  }
  throw tauriArgError(cmd, "source", `unknown variant \`${String(record.kind)}\`, expected one of \`folder\`, \`modrinth_app\`, \`official\``);
}

// ---------------------------------------------------------------- 来源与实例

function unrecognized(dir: string): IpcError {
  const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "unrecognized" } };
  return new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${dir}：未识别出其他启动器的实例`, detail);
}

/** 选的是 PCL、HMCL 这类启动器的游戏目录：与后端一样不当作来源，请玩家到「游戏目录」中打开。 */
function gameDirectory(dir: string): IpcError {
  const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "game_directory" } };
  return new IpcError(
    FOREIGN_INSTANCE_UNSUPPORTED,
    `无法导入 ${dir}：此文件夹是其他启动器的游戏目录。请在「游戏目录」中切换到或添加此文件夹，其中的版本将直接作为实例显示`,
    detail,
  );
}

/**
 * 选的已是落樱的游戏目录（当前的，或设置里已添加的）：与后端一样不称作其他启动器的，说明它已在用或切换过去即可。后端原文带产品名；
 * ipc/ 引不到品牌常量，假后端的原文略去它。
 */
function ownGameDirectory(dir: string): IpcError {
  if (samePath(dir, mockGameDir())) {
    const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "current_game_directory" } };
    return new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${dir}：此文件夹已是当前游戏目录，其中的版本已显示在实例库中`, detail);
  }
  const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "added_game_directory" } };
  return new IpcError(
    FOREIGN_INSTANCE_UNSUPPORTED,
    `无法导入 ${dir}：此文件夹已在游戏目录中。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示`,
    detail,
  );
}

function lastSegment(path: string): string {
  const last = path.split(/[\\/]/).filter((s) => s !== "").pop();
  if (last === undefined) throw new Error(`mock：绝对路径 ${path} 至少有一段`);
  return last;
}

/** 用户选的文件夹按路径里的字样认来源，认不出的都按 prism。 */
function launcherOfFolder(path: string): FolderLauncher {
  const lower = path.toLowerCase();
  if (lower.includes("curseforge")) return "curseforge";
  if (lower.includes("multimc")) return "multimc";
  return "prism";
}

/** 用户选的、不是夹具根目录的文件夹：以 \empty 结尾的认不出，其余是一个 Fabric 1.20.1 实例，名字取文件夹名。 */
function folderInstance(launcher: FolderLauncher, dir: string): MockForeignInstance {
  if (/[\\/]empty$/i.test(dir)) throw unrecognized(dir);
  return {
    dto: {
      source: { kind: "folder", launcher, dir },
      name: lastSegment(dir),
      // curseforge 来源的游戏文件直接在实例文件夹里，另两种在其下的 minecraft
      game_dir: launcher === "curseforge" ? dir : `${dir}\\minecraft`,
      minecraft: "1.20.1",
      loader: { kind: "fabric", version: "0.15.11" },
      unsupported: [],
      profile: null,
    },
    files: 640,
    bytes: 180 * MB,
    saves: { files: 120, bytes: 48 * MB },
    links: [],
    mapped: noMapping(),
  };
}

function sameRef(a: ForeignInstanceRef, b: ForeignInstanceRef): boolean {
  if (a.kind === "folder" && b.kind === "folder") return a.launcher === b.launcher && samePath(a.dir, b.dir);
  if (a.kind === "modrinth_app" && b.kind === "modrinth_app") return samePath(a.data_dir, b.data_dir) && a.profile.toLowerCase() === b.profile.toLowerCase();
  if (a.kind === "official" && b.kind === "official") return samePath(a.data_dir, b.data_dir) && a.file === b.file && a.profile === b.profile;
  return false;
}

/** 与后端一样按引用重读来源：夹具里的实例原样给出，别的文件夹按选文件夹的规则现认，库里没有的 modrinth_app 实例报不支持。 */
function instanceAt(ref: ForeignInstanceRef): MockForeignInstance {
  for (const source of SOURCES) {
    const found = source.instances.find((i) => sameRef(i.dto.source, ref));
    if (found !== undefined) return found;
  }
  if (ref.kind === "folder") return folderInstance(ref.launcher, ref.dir);
  if (ref.kind === "official") {
    const detail: ForeignInstanceUnsupportedDetail = { dir: ref.data_dir, reason: { kind: "profile_not_found" } };
    throw new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${ref.data_dir}：官方启动器中未找到此安装配置`, detail);
  }
  const dir = `${ref.data_dir}\\profiles\\${ref.profile}`;
  const detail: ForeignInstanceUnsupportedDetail = { dir, reason: { kind: "not_in_modrinth" } };
  throw new IpcError(FOREIGN_INSTANCE_UNSUPPORTED, `无法导入 ${dir}：Modrinth App 中未找到此实例`, detail);
}

function launcherOfRef(ref: ForeignInstanceRef): ForeignLauncher {
  switch (ref.kind) {
    case "folder":
      return ref.launcher;
    case "modrinth_app":
      return "modrinth_app";
    case "official":
      return "official";
  }
}

/** skipSaves 为真时不算存档目录，与后端同一口径。旧任务没有这个键，按假。 */
function skipsSaves(cmd: string, args: MockArgs): boolean {
  const raw = args.skipSaves;
  if (raw === undefined || raw === null) return false;
  if (typeof raw !== "boolean") throw tauriArgError(cmd, "skipSaves", "invalid type, expected a boolean");
  return raw;
}

/** 要复制的量：不复制存档时减去存档那一份。 */
function copied(found: MockForeignInstance, skipSaves: boolean): { files: number; bytes: number } {
  return skipSaves ? { files: found.files - found.saves.files, bytes: found.bytes - found.saves.bytes } : { files: found.files, bytes: found.bytes };
}

function sourceDto(source: MockForeignSource): RawForeignSource {
  return { launcher: source.launcher, root: source.root, instances: source.instances.map((i) => i.dto), broken: source.broken };
}

function scanFolder(args: MockArgs): RawForeignSource {
  const path = absolutePath("path", argReader("scan_foreign_folder", args).string("path"));
  const seeded = SOURCES.find((s) => samePath(s.root, path));
  if (seeded !== undefined) return sourceDto(seeded);
  if (isKnownMockGameDirectory(path)) throw ownGameDirectory(path);
  if (/[\\/]\.minecraft$/i.test(path)) throw gameDirectory(path);
  const launcher = launcherOfFolder(path);
  return { launcher, root: path, instances: [folderInstance(launcher, path).dto], broken: [] };
}

function previewImport(args: MockArgs): RawForeignImportPreview {
  const cmd = "preview_foreign_import";
  const found = instanceAt(parseRef(cmd, args.source));
  return { instance: found.dto, ...copied(found, skipsSaves(cmd, args)), links: found.links, mapped: found.mapped };
}

// ---------------------------------------------------------------- 映射结果写进实例设置

const DEFAULT_RESOLUTION = { width: 1280, height: 720 };

/**
 * 与后端 apply_mapped 一致：onlyDefaults 为真时只改此刻仍是默认值的项，已自定义的项按 SettingField 的顺序收进 kept。
 * 不改 current，返回改好的一份。
 */
function applyMapped(current: InstanceSettingsDto, mapped: RawMappedSettings, onlyDefaults: boolean): { next: InstanceSettingsDto; kept: SettingField[] } {
  const next: InstanceSettingsDto = { ...current };
  const kept: SettingField[] = [];
  const take = (field: SettingField, isDefault: boolean, write: () => void) => {
    if (onlyDefaults && !isDefault) kept.push(field);
    else write();
  };
  const { memory_mb, java, jvm_args, resolution, fullscreen, isolation, description } = mapped;
  if (memory_mb !== null) take("memory_mb", current.memory_mb === null, () => (next.memory_mb = memory_mb));
  if (java !== null) take("java", current.java === "auto", () => (next.java = java));
  if (jvm_args !== null) take("jvm_args", current.jvm_args === "", () => (next.jvm_args = jvm_args));
  // 跟随全局时存着的尺寸与全屏不生效：只写其中一项时，另一项不能跟着变成实例自己的设置
  if ((resolution !== null || fullscreen !== null) && current.window_follows_global === true) {
    next.resolution = { ...DEFAULT_RESOLUTION };
    next.fullscreen = false;
    next.window_follows_global = null;
  }
  const ownWindow = next.window_follows_global === false;
  if (resolution !== null) {
    const isDefault = next.resolution.width === DEFAULT_RESOLUTION.width && next.resolution.height === DEFAULT_RESOLUTION.height;
    take("resolution", !ownWindow && isDefault, () => {
      next.resolution = { ...resolution };
      next.window_follows_global = false;
    });
  }
  if (fullscreen !== null) {
    take("fullscreen", !ownWindow && !next.fullscreen, () => {
      next.fullscreen = fullscreen;
      next.window_follows_global = false;
    });
  }
  if (isolation !== null) take("isolation", current.isolation === "follow_global", () => (next.isolation = isolation));
  if (description !== null) take("description", current.description === null, () => (next.description = description));
  return { next, kept };
}

const SETTING_FIELDS: readonly SettingField[] = ["memory_mb", "java", "jvm_args", "resolution", "fullscreen", "isolation", "description"];

/** 去掉 fields 里的项，ignored 原样保留（与后端 MappedSettings::without 一致）。 */
function without(mapped: RawMappedSettings, fields: readonly SettingField[]): RawMappedSettings {
  const out: RawMappedSettings = { ...mapped };
  for (const field of fields) out[field] = null;
  return out;
}

/** 一项要改的都没有（不看 ignored）。 */
function isEmptyMapping(mapped: RawMappedSettings): boolean {
  return SETTING_FIELDS.every((field) => mapped[field] === null);
}

/** 实例此刻的设置。实例 mock 给的是它内部的那一份，只读不改。 */
function settingsOf(id: string): InstanceSettingsDto {
  return instanceHandlers.get_instance_settings({ id }) as InstanceSettingsDto;
}

// ---------------------------------------------------------------- 导入

/**
 * 假导入的节奏。默认的快节奏给 vitest：每拍只让出一次事件循环、不经计时器；浏览器预览换成与假安装同一拍（MOCK_STEP_MS），
 * 每一步都看得清。
 */
export type MockForeignPace = "fast" | "preview";
const PACE_STEP_MS: Readonly<Record<MockForeignPace, number>> = { fast: 0, preview: MOCK_STEP_MS };
/** 不报进度的一步停的拍数。 */
const IDLE_STEPS = 2;
let paceStepMs = PACE_STEP_MS.fast;

/** 换假导入的节奏。不随 reset 复位：它是看界面用的开关，不是假数据。 */
export function setMockForeignPace(pace: MockForeignPace): void {
  paceStepMs = PACE_STEP_MS[pace];
}

/** 等一拍，等完查取消。浏览器里没有 setImmediate，快节奏退回 0 ms 的计时器。 */
async function tick(taskId: string): Promise<void> {
  await new Promise<void>((resolve) => {
    if (paceStepMs > 0) setTimeout(resolve, paceStepMs);
    else if (typeof setImmediate === "function") setImmediate(resolve);
    else setTimeout(resolve, 0);
  });
  if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
}

interface MockBatch {
  files: number;
  bytes: number;
}

/**
 * 版本元数据那一步的假下载。同一次导入里任意两批的文件数与总字节不会都相同：前端按这两项认批次（复制那一批取实例自己的量，
 * 夹具里都与这几批不同）。
 */
const METADATA_BATCH: MockBatch = { files: 2, bytes: 196_608 };

/** 原版要下的本体、库与资源文件。 */
const VANILLA_FILES: MockBatch = { files: 1_240, bytes: 45_547_520 };

/** 加载器要下的：Fabric、Quilt 只有库，Forge、NeoForge 另有安装器。Java 按本机已有合适的版本走，不下载。 */
function loaderFiles(loader: PackLoader | null): MockBatch {
  if (loader === null) return { files: 0, bytes: 0 };
  switch (loader.kind) {
    case "fabric":
    case "quilt":
      return { files: 24, bytes: 7_864_320 };
    case "forge":
    case "neoforge":
      return { files: 25, bytes: 14_155_776 };
  }
}

/** 后端把原版与加载器要下的文件合用一份文件名额同时下载，进度是一整批。 */
function downloadsBatch(loader: PackLoader | null): MockBatch {
  const extra = loaderFiles(loader);
  return { files: VANILLA_FILES.files + extra.files, bytes: VANILLA_FILES.bytes + extra.bytes };
}

/** 一批假进度：MOCK_INSTALL_STEPS 条快照，每条之前等一拍，最后一条才全部完成。复制是本地任务，传输字节恒为 0。 */
async function fakeBatch(taskId: string, batch: MockBatch, local: boolean): Promise<void> {
  const speed = Math.round(batch.bytes / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000));
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await tick(taskId);
    const bytes = Math.round((batch.bytes * step) / MOCK_INSTALL_STEPS);
    const finished = step === MOCK_INSTALL_STEPS ? batch.files : Math.floor((batch.files * step) / MOCK_INSTALL_STEPS);
    emitCoreEvent({ task_id: taskId, kind: "download", total: batch.files, finished, bytes, total_bytes: batch.bytes, transferred: local ? 0 : bytes, speed });
  }
}

/** Forge、NeoForge 下载完还要排队跑处理器；Fabric、Quilt 的库已在下载那一步里，之后没有加载器的步骤。 */
function loaderSteps(loader: PackLoader | null): InstallPhase[] {
  if (loader === null) return [];
  switch (loader.kind) {
    case "fabric":
    case "quilt":
      return [];
    case "forge":
    case "neoforge":
      return ["loader_queue", "loader_processors"];
  }
}

/** 与后端同一张步骤表：读来源、取元数据、下载所需文件、加载器后续各步、复制，开着默认设置时最后套默认设置。 */
function importPlan(loader: PackLoader | null): InstallPhase[] {
  const plan: InstallPhase[] = ["foreign_read", "metadata", "downloads", ...loaderSteps(loader), "foreign_copy"];
  if (mockNewInstanceTemplate()) plan.push("template");
  return plan;
}

/** 这一步的假进度；不报进度的步骤为 null。 */
function batchOf(key: InstallPhase, loader: PackLoader | null, copy: MockBatch): MockBatch | null {
  switch (key) {
    case "metadata":
      return METADATA_BATCH;
    case "downloads":
      return downloadsBatch(loader);
    case "foreign_copy":
      return copy;
    default:
      return null;
  }
}

function nameError(name: string, rule: NameRule): IpcError {
  const { message, detail } = mockNameProblem(name, rule);
  return new IpcError("instance_name_invalid", `实例名 ${name} 不可用：${message}`, detail);
}

/** 与后端 validate_instance_name 加 ensure_modpack_name_free 一致：去掉首尾空白后校验写法；与游戏版本或已有实例同名（不分大小写）按重名。 */
function checkedName(raw: string, minecraft: string): string {
  const name = raw.trim();
  const rule = checkInstanceName(name, []);
  if (rule !== null) throw nameError(raw, rule);
  const lower = name.toLowerCase();
  if (lower === minecraft.toLowerCase() || mockInstanceIds().some((id) => id.toLowerCase() === lower)) throw nameError(name, "duplicate");
  return name;
}

/** 导入的实例设置：隔离一律开启，其余映射到的项全部写入。实例刚建好，都还是默认值。 */
function writeImportedSettings(id: string, mapped: RawMappedSettings): void {
  const { next } = applyMapped(settingsOf(id), { ...mapped, isolation: null }, false);
  instanceHandlers.set_instance_settings({ id, settings: { ...next, isolation: "enabled" } });
}

function importInstance(args: MockArgs): Promise<ForeignImportOutcomeDto> {
  const cmd = "import_foreign_instance";
  const read = argReader(cmd, args);
  const taskId = read.string("taskId");
  const source = parseRef(cmd, args.source);
  const requested = read.string("name");
  const skipSaves = skipsSaves(cmd, args);
  ensureMockGameDir(args, cmd);
  // 与后端一样，占用放在导入主体之外，导入无论怎样结束都在最后放开
  let hold: MockInstanceHold | null = null;
  return runMockTask(taskId, async () => {
    const found = instanceAt(source);
    const { minecraft, loader } = found.dto;
    const name = checkedName(requested, minecraft);
    // 实例名一定下来就以「安装」占住，连同将要继承的原版一起占到导入结束
    hold = acquireMockInstanceWithBases(name, "installing", [minecraft]);
    const copy = copied(found, skipSaves);
    const plan = importPlan(loader);
    for (const key of plan) {
      phase(taskId, plan, key);
      const batch = batchOf(key, loader, copy);
      if (batch === null) {
        for (let i = 0; i < IDLE_STEPS; i++) await tick(taskId);
      } else {
        await fakeBatch(taskId, batch, key === "foreign_copy");
      }
    }
    // 不写整合包记录：导入的实例与来源启动器不再有关联
    addMockInstance(name, minecraft, loader, null);
    const outcome: ForeignImportOutcomeDto = {
      version_id: name,
      version_dir: `${mockGameDir()}\\versions\\${name}`,
      launcher: launcherOfRef(source),
      copied_files: copy.files,
      copied_bytes: copy.bytes,
      skipped_links: [...found.links],
      ignored: found.mapped.ignored,
    };
    return { outcome, mapped: found.mapped };
  })
    .finally(() => {
      if (hold !== null) hold.release();
    })
    .then(({ outcome, mapped }) => {
      writeImportedSettings(outcome.version_id, mapped);
      return outcome;
    });
}

// ---------------------------------------------------------------- 其他启动器的版本设置

function byId(a: { id: string }, b: { id: string }): number {
  const [x, y] = [a.id.toLowerCase(), b.id.toLowerCase()];
  return x < y ? -1 : x > y ? 1 : 0;
}

/** 只列此刻在实例库里、有设置文件的实例，读不出的单列。只读，不占实例。 */
function previewLauncherSettings(): RawLauncherSettingsPreview {
  const ids = new Set(mockInstanceIds());
  const entries: LauncherSettingsEntryDto<IgnoredReasonDto>[] = [];
  const broken: LauncherSettingsBrokenDto<FailureReasonDto>[] = [];
  for (const file of launcherFiles()) {
    if (!ids.has(file.id)) continue;
    if (file.kind === "unreadable") {
      broken.push({ id: file.id, path: file.path, reason: { kind: "foreign_invalid", path: file.path, reason: file.reason } });
      continue;
    }
    const { kept } = applyMapped(settingsOf(file.id), file.mapped, true);
    entries.push({ id: file.id, source: file.source, changes: without(file.mapped, kept), kept });
  }
  return { game_dir: mockGameDir(), entries: entries.sort(byId), broken: broken.sort(byId) };
}

/** 一个实例按此刻的设置重算并写入，返回有没有改动；没有设置文件的实例不动。 */
function applyOne(id: string): boolean {
  const file = launcherFiles().find((f) => f.id === id);
  if (file === undefined) return false;
  if (file.kind === "unreadable") {
    const detail: ForeignInstanceInvalidDetail = { path: file.path, reason: file.reason };
    // ipc/ 引用不到文案表，原文里只写原因的种类
    throw new IpcError(FOREIGN_INSTANCE_INVALID, `无法解析 ${file.path}：${file.reason.kind}`, detail);
  }
  const { next, kept } = applyMapped(settingsOf(id), file.mapped, true);
  if (isEmptyMapping(without(file.mapped, kept))) return false;
  instanceHandlers.set_instance_settings({ id, settings: next });
  return true;
}

/** 与后端同序：先校验参数、再核对游戏目录，之后逐个以「改动」占住实例写入，遇到第一个错误即停，已写的保留。 */
function applyLauncherSettings(args: MockArgs): LauncherSettingsAppliedDto {
  const cmd = "apply_launcher_settings";
  const ids = argReader(cmd, args).strings("ids");
  if (ids.length === 0) throw invalidArgument("ids", "ids 不能为空");
  if (ids.some((id) => id.trim() === "")) throw invalidArgument("ids", "ids 中有空的实例 id");
  ensureMockGameDir(args, cmd);
  const applied: string[] = [];
  for (const id of ids) {
    if (withMockInstance(id, "modifying", () => applyOne(id))) applied.push(id);
  }
  return { applied };
}

export const handlers: MockHandlers = {
  scan_foreign_launchers: () => SOURCES.map(sourceDto),
  scan_foreign_folder: scanFolder,
  preview_foreign_import: previewImport,
  import_foreign_instance: importInstance,
  preview_launcher_settings: previewLauncherSettings,
  apply_launcher_settings: applyLauncherSettings,
};
