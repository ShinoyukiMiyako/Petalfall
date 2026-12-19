import type { MoveFollowUpReasonDto, StampProblemDto } from "../../backend-reasons";
import type { ClonePreviewWire, NotReadyReasonDto } from "../../clone-upgrade";
import type { ConfigDto } from "../../config";
import { IpcError } from "../../errors";
import {
  checkInstanceName,
  unreadableNameChar,
  LOADER_CHOICES,
  type BackupKind,
  type BackupResultDto,
  type BrokenReasonDto,
  type CoverImageSlotDto,
  type DeletionPreviewDto,
  type ExportResultDto,
  type FolderTarget,
  type IncompleteDto,
  type InstallResultDto,
  type InstanceActivity,
  type InstanceContentDto,
  type InstanceDto,
  type InstanceModpackDto,
  type InstanceSettingsDto,
  type InstallSpecDto,
  type IsolationOverride,
  type LaunchHooksDto,
  RESERVED_ENV_NAMES,
  type LoaderChoice,
  type LoaderVersionDto,
  type ManifestWire,
  type OptiFineBuildDto,
  type ManifestVersionDto,
  type NameRule,
  type RepairRefusalDto,
  type RepairResultDto,
  type TemplateFileDto,
  type TemplateInfoDto,
  type TemplateOutcomeDto,
  type UnrepairableDto,
  type VersionRequirementsDto,
  TEMPLATE_FILES,
  TEMPLATE_SOURCE_EMPTY_ERROR_CODE,
  INSTANCE_MOVE_BLOCKED_ERROR_CODE,
  type DataFormatUnreadableDto,
  type GameDirDataTooNewDto,
  type MoveBlockerDto,
  type MoveFollowUpDto,
  type MoveOutcomeDto,
  type MovePreviewDto,
  type RecoverableWorldDto,
  type RecoverableWorldsDto,
  type RestoreResultDto,
  type WorldBackupDto,
  type WorldBackupListDto,
  type WorldDto,
  type WorldSourceDto,
} from "../../instances";
import type { InstallPhase } from "../../../domain/types";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import {
  addExtraDirectory,
  ensureMockGameDir,
  followMockSelection,
  handlers as configHandlers,
  isKnownMockGameDirectory,
  isMockPathWithin,
  mockDirectoryVersions,
  mockGameDir,
  mockGameDirectoryName,
  mockNewInstanceTemplate,
  mockWorldBackupSettings,
  recordMockMovedVersions,
  samePath,
  validateMockMoveTarget,
} from "./config";
import { forgetMockUpgradeRecord, renameMockUpgradeRecord } from "./instance-upgrade";
import { forgetMockLaunchRecords, mockCrashReport, mockPlayRecordsError, mockPlaySummary, renameMockLaunchRecords, takeMockPlayRecordsFailure } from "./launch";
import { forgetMockModpackSync, renameMockModpackSync } from "./modpack-sync";
import { forgetMockMods, mockInstance as mockModsInstance, mockModFileCount, renameMockMods } from "./mods";
import { forgetMockPinnedInstance, renameMockPinnedInstance } from "./system";
import { beginMockTask, endMockTask, isMockTaskCancelled, untilMockTaskResumed } from "./tasks";

// ipc/ 只能以类型方式引用别的模块，事件名与上限在这里按后端各写一份。
const CORE_EVENT = "petalfall://core-event";
const SIDEBAR_PIN_MAX = 5;
const FOLDER_TARGETS: readonly FolderTarget[] = [
  "game_dir",
  "data_dir",
  "launcher_logs",
  "instance",
  "mods",
  "saves",
  "resourcepacks",
  "shaderpacks",
  "logs",
  "session_logs",
  "screenshots",
  "world",
  "world_datapacks",
];

/** 假安装、假补全每一步之间的间隔，测试用假时钟按它推进。 */
export const MOCK_STEP_MS = 300;
/** 假安装的步数（每步推一次进度）。 */
export const MOCK_INSTALL_STEPS = 5;

const DAY = 86_400_000;
const MB = 1_048_576;
const GIB = 1024 * MB;

/** 后端的备份根（<游戏目录>/.petalfall/backups），按模拟配置的当前游戏目录拼出；ipc/ 引用不到元数据目录名常量，mock 按后端的布局写一份。 */
function mockBackupsRoot(): string {
  return `${mockGameDir().replace(/[\\/]+$/, "")}\\.petalfall\\backups`;
}

export const NAME_MESSAGES: Record<Exclude<NameRule, "unreadable">, string> = {
  empty: "请输入实例名称",
  too_long: "名称最多 32 个字",
  illegal_char: '名称中不能包含 \\ / : * ? " < > | 这些字符',
  reserved: "Windows 不允许将此名称用作文件夹名",
  leading_dot: "名称不能以 . 开头",
  duplicate: "已存在同名实例，请使用其他名称",
};

/** 名称不满足一条规则时的说明与 detail，与后端一致：Java 读不了的带上是哪个字符。 */
export function mockNameProblem(name: string, rule: NameRule): { message: string; detail: { rule: NameRule; name: string; char?: string } } {
  if (rule !== "unreadable") return { message: NAME_MESSAGES[rule], detail: { rule, name } };
  const char = unreadableNameChar(name);
  if (char === null) throw new Error(`mock：「${name}」里没有 Java 读不了的字符`);
  return { message: `此电脑上的 Java 无法读取「${char}」，请更换此字符`, detail: { rule, name, char } };
}

/** 假装系统代码页只表示得了这些非 ASCII 字符；null 为什么字符都表示得了。 */
let nameCharset: string | null = null;

export function setMockNameCharset(charset: string | null): void {
  nameCharset = charset;
}

const LOADER_NAMES: Record<LoaderChoice, string> = {
  fabric: "Fabric",
  quilt: "Quilt",
  forge: "Forge",
  neoforge: "NeoForge",
};

// ---------------------------------------------------------------- 假数据

/** 由设置、内容、整合包记录与启动 mock 现算的字段，不在 dto 里另存一份。 */
type DerivedField =
  | "activity"
  | "used_by"
  | "base_busy"
  | "description"
  | "cover"
  | "cover_image"
  | "cover_image_hue"
  | "background"
  | "background_image"
  | "memory_mb"
  | "isolation"
  | "playtime_min"
  | "last_played_at"
  | "play_error"
  | "dir_error"
  | "mod_count"
  | "world_count"
  | "resource_pack_count"
  | "isolated"
  | "name_on_java_path"
  | "modpack"
  | "modpack_error"
  | "signed_pack"
  | "last_crash_at"
  | "last_crash_error"
  | "unrepairable";

interface MockInstance {
  dto: Omit<InstanceDto, DerivedField>;
  settings: InstanceSettingsDto;
  /** 从整合包导入时记下的整合包；手动新建的实例为 null。 */
  modpack: InstanceModpackDto | null;
  /** 是否为自托管签名清单订阅的实例；缺省按 false 处理。 */
  signedPack?: boolean;
  /** 启动前后命令与环境变量；没设过时缺省。复制实例时不随复制，与后端一致。 */
  hooks?: LaunchHooksDto;
  /** 传统布局的加载器版本经 inheritsFrom 指向的原版实例。 */
  inheritsFrom: string | null;
  content: InstanceContentDto;
  sizeBytes: number;
  fileCount: number;
  /** 实例卡面图片目录（.petalfall/cover/）里此刻在盘上的文件名：设置可以引用盘上没有的名字，列表给取图键只认在盘上的。 */
  coverFiles: string[];
  /**
   * 实例目录顶层一份名字对不上的版本 JSON（别人打包时把实例目录改了名，里面的文件还叫原来的名字），id 与文件名一致；没有为 null。
   * 缺版本 JSON 又没有记录时补全的拒绝据此提改名，实例改成 name 后照它认出版本。
   */
  misnamedJson: MisnamedVersionJson | null;
  /**
   * 版本目录的 mods 或 saves 里有没有内容。有就强制隔离，全局档位与实例设置都压不过，与后端 has_existing_mods_or_saves 一致。
   * 隔离时实例的 Mod 与存档就在版本目录里，占用放开、加存档时按那一刻重记（见 noteVersionDirData）；不隔离时装进去、删掉的
   * 都在共用目录，这一项不变。
   */
  versionDirData: boolean;
}

interface MisnamedVersionJson {
  /** 文件名去掉 .json，也是版本 JSON 里的 id。 */
  name: string;
  mcVersion: string;
  loaders: InstanceDto["loaders"];
  javaMajor: number;
}

function defaultSettings(): InstanceSettingsDto {
  return {
    description: null,
    cover: null,
    cover_image: null,
    background: "follow",
    background_image: null,
    isolation: "follow_global",
    memory_mb: null,
    java: "auto",
    jvm_args: "",
    resolution: { width: 1280, height: 720 },
    fullscreen: false,
  };
}

function emptyContent(): InstanceContentDto {
  return { resource_packs: [], shader_packs: [], worlds: [] };
}

/**
 * 版本能否直达，与后端一样只看启动参数规则；mock 没有版本 JSON，按版本号推出真实版本 JSON 里的规则：
 * 23w14a（1.20 的快照）起有 Quick Play 的单人、多人规则；1.6 起是带 --username 的选项式启动参数，
 * 后端改追加 --server / --port，只能加入服务器；再早的位置参数式两样都不支持。按年份编号的新版本都在 1.20 之后。
 */
function quickPlayOf(mc: string): InstanceDto["quick_play"] {
  const both = { singleplayer: true, multiplayer: true };
  const legacy = { singleplayer: false, multiplayer: true };
  const snapshot = /^(\d{2})w(\d{2})[a-z]$/.exec(mc);
  if (snapshot !== null) return Number(snapshot[1]) * 100 + Number(snapshot[2]) >= 2314 ? both : legacy;
  const release = /^1\.(\d+)/.exec(mc);
  if (release === null) return both;
  const minor = Number(release[1]);
  return minor >= 20 ? both : minor >= 6 ? legacy : { singleplayer: false, multiplayer: false };
}

function readyDto(
  id: string,
  mc: string,
  loaders: InstanceDto["loaders"],
  javaMajor: number,
  createdAt: number | null,
): MockInstance["dto"] {
  return {
    id,
    status: "ready",
    broken_reason: null,
    mc_version: mc,
    loaders,
    release_type: "release",
    is_release: true,
    java_major: javaMajor,
    quick_play: quickPlayOf(mc),
    settings_error: null,
    incomplete: null,
    created_at: createdAt,
  };
}

function seedInstances(): MockInstance[] {
  const now = Date.now();
  return [
    {
      dto: readyDto("1.21.1", "1.21.1", [], 21, now - 40 * DAY),
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 31 * MB,
      fileCount: 4,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
    {
      dto: readyDto("樱花生存", "1.21.1", [{ kind: "fabric", version: "0.16.10" }], 21, now - 12 * DAY),
      settings: { ...defaultSettings(), description: "和朋友的周末服务器", cover: "cherry_planks", memory_mb: 6144 },
      modpack: null,
      inheritsFrom: null,
      content: {
        resource_packs: [
          { file_name: "Faithful 32x.zip", is_dir: false, size_bytes: 24 * MB, modified_at: now - 10 * DAY, load_order: 1 },
          { file_name: "旧材质", is_dir: true, size_bytes: 3 * MB, modified_at: now - 30 * DAY, load_order: null },
        ],
        shader_packs: [
          { file_name: "ComplementaryReimagined_r5.3.zip", is_dir: false, size_bytes: 2 * MB, modified_at: now - 9 * DAY, active: true },
        ],
        worlds: [
          {
            dir_name: "New World",
            level_status: "ok",
            level_error: null,
            name: "樱花谷",
            mode: "survival",
            last_played: now - DAY,
            game_version: "1.21.1",
            size_bytes: 180 * MB,
            modified_at: now - DAY,
          },
          {
            dir_name: "坏档",
            level_status: "unreadable",
            level_error: "level.dat 不是有效的 gzip 数据",
            name: null,
            mode: null,
            last_played: null,
            game_version: null,
            size_bytes: 2 * MB,
            modified_at: now - 20 * DAY,
          },
        ],
      },
      sizeBytes: 420 * MB,
      fileCount: 1830,
      coverFiles: [],
      misnamedJson: null,
      // 隔离着装的 Mod 与存档都在版本目录里：全局档位改成关闭也照样隔离
      versionDirData: true,
    },
    // 下面四个实例是 Mod、发现与启动各自 mock 里种好数据的实例：浏览器里从实例列表点进去，各页看到的是同一批实例。
    {
      dto: readyDto("1.20.1-Fabric", "1.20.1", [{ kind: "fabric", version: "0.15.11" }], 17, now - 60 * DAY),
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 96 * MB,
      fileCount: 410,
      coverFiles: [],
      misnamedJson: null,
      // Mod mock 给它种了 Mod
      versionDirData: true,
    },
    {
      dto: readyDto("1.20.1-Forge", "1.20.1", [{ kind: "forge", version: "47.2.0" }], 17, now - 55 * DAY),
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 120 * MB,
      fileCount: 520,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
    {
      dto: readyDto("1.21", "1.21", [], 21, now - 50 * DAY),
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 30 * MB,
      fileCount: 4,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
    {
      dto: readyDto("1.21.1-Fabric", "1.21.1", [{ kind: "fabric", version: "0.16.10" }], 21, now - 20 * DAY),
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: {
        resource_packs: [],
        shader_packs: [],
        worlds: [
          {
            dir_name: "新的世界",
            level_status: "ok",
            level_error: null,
            name: "新的世界",
            mode: "survival",
            last_played: now - 3 * DAY,
            game_version: "1.21.1",
            size_bytes: 40 * MB,
            modified_at: now - 3 * DAY,
          },
          {
            dir_name: "生存",
            level_status: "ok",
            level_error: null,
            name: "生存",
            mode: "survival",
            last_played: now - 8 * DAY,
            game_version: "1.21.1",
            size_bytes: 85 * MB,
            modified_at: now - 8 * DAY,
          },
        ],
      },
      sizeBytes: 210 * MB,
      fileCount: 900,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: true,
    },
    {
      dto: readyDto("RLCraft", "1.12.2", [{ kind: "forge", version: "14.23.5.2860" }], 8, now - 90 * DAY),
      settings: { ...defaultSettings(), memory_mb: 8192, isolation: "enabled" },
      modpack: { platform: "curseforge", project_id: "285109", version_id: "4612979", name: "RLCraft", version: "2.9.3" },
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 1300 * MB,
      fileCount: 9200,
      coverFiles: [],
      misnamedJson: null,
      // Mod mock 给它种了 Mod
      versionDirData: true,
    },
    {
      dto: {
        id: "没装完",
        status: "broken",
        broken_reason: { kind: "missing_json" },
        mc_version: null,
        loaders: [],
        release_type: null,
        is_release: false,
        java_major: null,
        quick_play: null,
        settings_error: null,
        incomplete: {
          kind: "install",
          outcome: "failed",
          started_at: now - 2 * DAY,
          spec: { mc_version: "1.20.1", loader: "neoforge", loader_version: "47.1.106", optifine: null },
          error: { code: "download_failed", message: "库 阶段有 3/41 个文件下载失败" },
        },
        created_at: now - 2 * DAY,
      },
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 12 * MB,
      fileCount: 3,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
    // 从旧电脑拷过来时漏了版本 JSON，启动器也没记下当初装的是什么：补全修不好，与上面那个修得好的损坏实例对照着看
    {
      dto: {
        id: "旧电脑拷来的",
        status: "broken",
        broken_reason: { kind: "missing_json" },
        mc_version: null,
        loaders: [],
        release_type: null,
        is_release: false,
        java_major: null,
        quick_play: null,
        settings_error: null,
        incomplete: null,
        created_at: now - 200 * DAY,
      },
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 640 * MB,
      fileCount: 2100,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
    // 朋友打包发来时把实例目录改了名，里面的版本 JSON 还叫原来的名字：补全修不好，列表给出改名目标，改回那个名字就认得出来
    {
      dto: {
        id: "朋友发来的",
        status: "broken",
        broken_reason: { kind: "missing_json" },
        mc_version: null,
        loaders: [],
        release_type: null,
        is_release: false,
        java_major: null,
        quick_play: null,
        settings_error: null,
        incomplete: null,
        created_at: now - 30 * DAY,
      },
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 380 * MB,
      fileCount: 1400,
      coverFiles: [],
      misnamedJson: { name: "1.20.1-NeoForge", mcVersion: "1.20.1", loaders: [{ kind: "neoforge", version: "47.1.106" }], javaMajor: 17 },
      versionDirData: false,
    },
    // 实例放在网盘的同步文件夹里，同步程序正锁着版本 JSON：读不出来，记着当初装的是什么也修不好；文件可能完好，放开占用后重新扫描就读得出来；它还带着安装标记，扫描后还要再修复一次。
    // 路径是种子所在的默认游戏目录，message 与后端 Io 错误的写法一致。
    {
      dto: {
        id: "网盘同步的",
        status: "broken",
        broken_reason: {
          kind: "unreadable",
          message: "文件 IO 失败: D:\\Games\\Launcher\\.minecraft\\versions\\网盘同步的\\网盘同步的.json：另一个程序正在使用此文件，进程无法访问。 (os error 32)",
          path: "D:\\Games\\Launcher\\.minecraft\\versions\\网盘同步的\\网盘同步的.json",
          cause: "另一个程序正在使用此文件，进程无法访问。 (os error 32)",
        },
        mc_version: null,
        loaders: [],
        release_type: null,
        is_release: false,
        java_major: null,
        quick_play: null,
        settings_error: null,
        incomplete: {
          kind: "install",
          outcome: "pending",
          started_at: now - 6 * DAY,
          spec: { mc_version: "1.21.1", loader: "fabric", loader_version: "0.16.10", optifine: null },
          error: null,
        },
        created_at: now - 6 * DAY,
      },
      settings: defaultSettings(),
      modpack: null,
      inheritsFrom: null,
      content: emptyContent(),
      sizeBytes: 260 * MB,
      fileCount: 980,
      coverFiles: [],
      misnamedJson: null,
      versionDirData: false,
    },
  ];
}

// ---------------------------------------------------------------- 存档备份

/**
 * 作用域 -> 存档文件夹名 -> 备份表。隔离实例的备份记在实例 id 下，不隔离的都记在 SHARED_BACKUPS 下，与后端的备份目录一样分层。
 * 不分新旧顺序，列出时再按 created_at 倒序。
 */
type BackupBook = Record<string, Record<string, WorldBackupDto[]>>;

/** 不隔离的实例共用的那一层备份；实例 id 不会含星号，不与任何实例相撞。 */
const SHARED_BACKUPS = "*shared";

function backupEntry(createdAt: number, kind: BackupKind, sizeBytes: number, levelName: string | null): WorldBackupDto {
  return { file: `${createdAt}-${kind}.zip`, kind, created_at: createdAt, size_bytes: sizeBytes, level_name: levelName };
}

/** 樱花生存的「New World」带着两份自动、一份手动：备份列表弹窗在浏览器里打开就有东西看。 */
function seedBackups(): BackupBook {
  const now = Date.now();
  return {
    樱花生存: {
      "New World": [
        backupEntry(now - 2 * 3_600_000, "auto", 172 * MB, "樱花谷"),
        backupEntry(now - DAY - 4 * 3_600_000, "manual", 168 * MB, "樱花谷"),
        backupEntry(now - 3 * DAY, "auto", 160 * MB, "樱花村"),
      ],
    },
  };
}

/** 备份清单无法解析的一个存档：scope 同 BackupBook 的键，world 是存档文件夹名。 */
interface UnreadableBackupIndex {
  scope: string;
  world: string;
}

/** 已删除的实例「空岛整合包」留下的备份清单写坏了：浏览器里打开「从备份恢复」就看得到清单无法解析的提示。 */
function seedUnreadableIndexes(): UnreadableBackupIndex[] {
  return [{ scope: "空岛整合包", world: "空岛" }];
}

/** 作用域 scope 下存档 world 的备份目录，与后端的备份目录同一布局。 */
function scopeDir(scope: string, world: string): string {
  return scope === SHARED_BACKUPS ? `${mockBackupsRoot()}\\shared\\${world}` : `${instanceBackupsDir(scope)}\\${world}`;
}

/** 隔离实例 id 名下的备份目录。 */
function instanceBackupsDir(id: string): string {
  return `${mockBackupsRoot()}\\instances\\${id}`;
}

interface ManifestSeed {
  id: string;
  type: string;
  loaders: LoaderChoice[];
  java: number;
  /** null：版本 JSON 有一项没标大小，与后端给不出体积时一致。 */
  downloadBytes: number | null;
}

const MANIFEST: ManifestSeed[] = [
  { id: "1.21.1", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 21, downloadBytes: 712 * MB },
  { id: "1.21", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 21, downloadBytes: 706 * MB },
  { id: "24w14a", type: "snapshot", loaders: ["fabric"], java: 21, downloadBytes: 698 * MB },
  { id: "1.20.1", type: "release", loaders: ["fabric", "quilt", "forge", "neoforge"], java: 17, downloadBytes: 655 * MB },
  { id: "1.12.2", type: "release", loaders: ["forge"], java: 8, downloadBytes: 238 * MB },
  { id: "1.5.2", type: "release", loaders: [], java: 8, downloadBytes: null },
];

const LOADER_VERSIONS: Partial<Record<`${LoaderChoice}:${string}`, LoaderVersionDto[]>> = {
  "fabric:1.21.1": [
    { version: "0.16.10", stable: true },
    { version: "0.16.9", stable: true },
    { version: "0.16.8-beta", stable: false },
  ],
  "fabric:1.21": [
    { version: "0.16.10", stable: true },
    { version: "0.15.11", stable: true },
  ],
  "fabric:24w14a": [{ version: "0.16.10", stable: true }],
  "fabric:1.20.1": [{ version: "0.16.10", stable: true }],
  "quilt:1.21.1": [
    { version: "0.27.1", stable: true },
    { version: "0.27.2-beta.1", stable: false },
  ],
  "quilt:1.21": [{ version: "0.27.1", stable: true }],
  "quilt:1.20.1": [{ version: "0.27.1", stable: true }],
  "forge:1.21.1": [
    { version: "52.0.20", stable: true },
    { version: "52.0.2", stable: true },
  ],
  "forge:1.21": [{ version: "51.0.33", stable: true }],
  "forge:1.20.1": [
    { version: "47.3.0", stable: true },
    { version: "47.2.0", stable: true },
  ],
  "forge:1.12.2": [{ version: "14.23.5.2860", stable: true }],
  "neoforge:1.21.1": [
    { version: "21.1.77", stable: true },
    { version: "21.1.9-beta", stable: false },
  ],
  "neoforge:1.21": [
    { version: "21.0.167", stable: true },
    { version: "21.0.10-beta", stable: false },
  ],
  "neoforge:1.20.1": [{ version: "47.1.106", stable: true }],
};

/** BMCLAPI 收录的 OptiFine 正式版，新的在前；forgeMin 是它声明需要的最低 Forge 版本，null 为不支持 Forge。 */
const OPTIFINE_BUILDS: Partial<Record<string, { edition: string; forgeMin: string | null }[]>> = {
  "1.21.1": [{ edition: "HD_U_J1", forgeMin: "52.0.16" }],
  "1.20.1": [
    { edition: "HD_U_I6", forgeMin: "47.2.18" },
    { edition: "HD_U_I5", forgeMin: "47.0.35" },
  ],
  "1.12.2": [{ edition: "HD_U_G5", forgeMin: "14.23.5.2847" }],
};

/** 点分数字版本号逐段比较，只给假后端比 Forge 版本用。 */
function compareDotted(a: string, b: string): number {
  const left = a.split(".").map(Number);
  const right = b.split(".").map(Number);
  for (let i = 0; i < Math.max(left.length, right.length); i++) {
    const diff = (left[i] ?? 0) - (right[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

function mockOptiFineBuilds(mcVersion: string, forgeVersion: string | null): OptiFineBuildDto[] {
  return (OPTIFINE_BUILDS[mcVersion] ?? []).map((build) => ({
    edition: build.edition,
    forge_fit: forgeVersion === null ? null : build.forgeMin === null ? "unsupported" : compareDotted(forgeVersion, build.forgeMin) >= 0 ? "fits" : "needs_newer",
  }));
}

let instances: MockInstance[] = seedInstances();
let pins: string[] = ["樱花生存", "1.21.1"];

/** 数据目录里的默认设置；null 为没有。配置里的开关在 mock 里恒为开。 */
interface MockTemplate {
  files: TemplateFileDto[];
  source_instance: string | null;
  saved_at: number | null;
}
let template: MockTemplate | null = null;
let backups: BackupBook = seedBackups();
/** 清单无法解析的备份目录。只由种子与 setMockUnreadableBackupIndexes 设定，不随快照存，刷新后回到种子。 */
let unreadableIndexes: UnreadableBackupIndex[] = seedUnreadableIndexes();
// 实例上的全部占用，键不分大小写，与后端 InstanceLocks 一致：同一实例可以同时有几件兼容的事。
// usedBy 只在 inherited 时有：正以这个实例为基底的那个实例；readsOnly 为真时那个实例只读这里（移到其他游戏目录）。
const holds = new Map<string, { token: number; id: string; activity: InstanceActivity; usedBy: string | null; readsOnly: boolean }[]>();
let nextHoldToken = 0;

// ---------------------------------------------------------------- 共用

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

function optStr(args: MockArgs, key: string): string | null {
  const value = args[key];
  if (value === null || value === undefined) return null;
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串或 null`);
  return value;
}

function invalid(field: string, reason: string, message: string, extra: Record<string, unknown> = {}): IpcError {
  return new IpcError("invalid_argument", message, { field, reason, ...extra });
}

function isSafeId(id: string): boolean {
  return id !== "" && !id.startsWith(".") && !/[\\/:\0]/.test(id);
}

function find(id: string): MockInstance | undefined {
  return instances.find((i) => i.dto.id === id);
}

/** 与后端一样：id 不能安全拼进路径报 invalid_argument，不存在报 version_not_installed。 */
function requireInstance(id: string): MockInstance {
  if (!isSafeId(id)) throw invalid("id", "unsafe_id", `实例 id 不合法：${JSON.stringify(id)}`, { id });
  const found = find(id);
  if (!found) throw new IpcError("version_not_installed", `本地未安装版本 ${id}`, { id });
  return found;
}

/** 与后端的改名、新建与复制一致：按实例名规则校验，不分大小写查重。like 是照着谁的布局判 Java 读不读得了，新建为 null。 */
export function checkMockName(name: string, current: string | null, like: string | null): void {
  const rule = checkInstanceName(
    name,
    instances.map((i) => i.dto.id),
    current,
    like === null || nameOnJavaPathOf(requireInstance(like)),
  );
  if (rule === null) return;
  const { message, detail } = mockNameProblem(name, rule);
  throw new IpcError("invalid_argument", `实例名称「${name}」不可用：${message}`, { field: "name", ...detail });
}

/** 同一实例上几件事并行时的先后：实例自己的事（备份存档也算）最要紧，Mod 与设置的改动其次，被当作基底最后，与后端的 report_rank 一致。 */
function reportRank(activity: InstanceActivity): number {
  if (activity === "modifying") return 1;
  if (activity === "inherited") return 2;
  return 0;
}

/** 有几件事并行时报最值得界面知道的那一件。 */
function activityOf(id: string): InstanceActivity | null {
  const held = holds.get(id.toLowerCase());
  if (held === undefined) return null;
  let primary = held[0];
  for (const entry of held) if (reportRank(entry.activity) < reportRank(primary.activity)) primary = entry;
  return primary.activity;
}

/** 版本 id 此刻在做的事，口径同列表的 activity。不在实例库里的依赖版本也从这张表上取，与后端共用一张占用表一致。 */
export function mockVersionActivity(id: string): InstanceActivity | null {
  return activityOf(id);
}

/** 正以它为基底的实例；有几个时报最早占到的那个，与 instance_busy 报的是同一个。 */
function usedByOf(id: string): string | null {
  const held = holds.get(id.toLowerCase());
  if (held === undefined) return null;
  const user = held.find((h) => h.usedBy !== null);
  return user === undefined ? null : user.usedBy;
}

/** 继承链上第一个容不下基底占用的基底，与后端 InstanceLocks::blocking_base 一致。 */
function baseBusyOf(id: string): InstanceDto["base_busy"] {
  for (const base of mockInheritanceChain(id)) {
    const held = holds.get(base.toLowerCase());
    const conflicts = held === undefined ? [] : held.filter((h) => !compatible("inherited", h.activity));
    if (conflicts.length > 0) {
      let conflict = conflicts[0];
      for (const h of conflicts) if (reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
      return { id: base, activity: conflict.activity };
    }
  }
  return null;
}

const ACTIVITY_LABELS: Record<InstanceActivity, string> = {
  installing: "安装",
  repairing: "补全文件",
  renaming: "重命名",
  deleting: "删除",
  launching: "启动",
  running: "运行",
  modifying: "改动 Mod、资源或设置",
  inherited: "被其他实例使用",
  backing_up: "处理存档",
  moving: "移动到其他游戏目录",
  cloning: "复制",
  upgrading: "升级游戏版本",
};

/**
 * 两件事能否同时在一个实例上进行，与后端 InstanceActivity::compatible_with 同一张表：Mod、资源与设置的改动彼此兼容，
 * 也与启动、运行中的游戏、存档备份兼容；被别的实例当作基底时，基底照样能改动、备份存档，几个实例也能同时以它为基底，基底自己的
 * 启动、运行与之互斥（游戏映射着 natives，用它的实例写不了）；备份要读整个存档，游戏开着会边写边打包，所以与启动、运行互斥，
 * 同一实例也只备份一份，兼容集合比运行宽，游戏退出后才能原地转过去；复制只整份读实例目录，只与另一份复制、被当作基底并行；
 * 新建、补全、改名、删除、移到其他游戏目录、升级游戏版本会挪走或重写整个目录，与任何事都互斥。
 */
function compatible(a: InstanceActivity, b: InstanceActivity): boolean {
  if (a === "modifying") return b === "modifying" || b === "launching" || b === "running" || b === "backing_up" || b === "inherited";
  if (a === "inherited") return b === "modifying" || b === "backing_up" || b === "inherited" || b === "cloning";
  if (a === "cloning") return b === "cloning" || b === "inherited";
  if (a === "backing_up") return b === "modifying" || b === "inherited";
  return (a === "launching" || a === "running") && b === "modifying";
}

/**
 * 已有的一份占用容不容得下再来一份 activity，与后端 Hold::admits 一致：先看两件事本身；移动只读基底，基底的游戏已经跑起来时
 * 另行放行，基底还在启动时不行（启动会补写客户端 jar）。
 */
function admits(held: { activity: InstanceActivity; readsOnly: boolean }, activity: InstanceActivity, readsOnly: boolean): boolean {
  return compatible(activity, held.activity) || (readsOnly && held.activity === "running") || (held.readsOnly && activity === "running");
}

/** 实例上的一份占用。release 放开它；setActivity 只用于转向兼容集合不比原来窄的事（启动转运行、运行转备份）。 */
export interface MockInstanceHold {
  release(): void;
  setActivity(activity: InstanceActivity): void;
}

/** 实例连同基底的占用。intoBackup 是后端的 into_backup：游戏退出转自动备份，实例原地转成备份，基底当即放开。 */
export interface MockChainHold extends MockInstanceHold {
  intoBackup(): void;
}

/** instance_busy 的形状与后端 busy() 一致：detail 带实例 id 与正在做的事，基底占用再带正在用它的实例。 */
function busyError(id: string, activity: InstanceActivity, usedBy: string | null = null): IpcError {
  if (usedBy !== null) {
    return new IpcError("instance_busy", `实例 ${id} 正在被实例 ${usedBy} 使用，请稍后重试`, { id, activity, used_by: usedBy });
  }
  return new IpcError("instance_busy", `实例 ${id} 正在${ACTIVITY_LABELS[activity]}，请稍后重试`, { id, activity });
}

/** 占住实例做 activity；有与它不兼容的事在做时报 instance_busy，形状与后端一致。 */
export function acquireMockInstance(id: string, activity: InstanceActivity): MockInstanceHold {
  if (activity === "inherited") throw new Error("mock：基底占用要记下使用者，只经 acquireMockInstanceWithBases 占");
  return hold(id, activity, null, false);
}

/**
 * 占住实例 id 做 activity，同时以它的名义占住继承链上的基底 bases，与后端 acquire_with_bases 一致：先占实例自己，
 * 再依次占基底，任一处冲突报 instance_busy（基底被占时 detail.id 是那个基底），已占到的一并放开；与 id 同名或
 * 彼此只差大小写的基底只占一次。setActivity 只改实例自己那一份。
 */
export function acquireMockInstanceWithBases(id: string, activity: InstanceActivity, bases: readonly string[]): MockChainHold {
  const own = acquireMockInstance(id, activity);
  const keys = new Set([id.toLowerCase()]);
  let held: MockInstanceHold[] = [];
  const readsOnly = activity === "moving";
  try {
    for (const base of bases) {
      const key = base.toLowerCase();
      if (keys.has(key)) continue;
      keys.add(key);
      held.push(hold(base, "inherited", id, readsOnly));
    }
  } catch (error) {
    for (const h of held) h.release();
    own.release();
    throw error;
  }
  return {
    release: () => {
      for (const h of held) h.release();
      own.release();
    },
    setActivity: (next) => own.setActivity(next),
    intoBackup: () => {
      own.setActivity("backing_up");
      for (const h of held) h.release();
      held = [];
    },
  };
}

/**
 * id 继承链上除它自己以外的实例，由近及远，与后端 inheritance_chain 一致：链上某一环不在时停在那一环（它的 id
 * 已收进结果），判环不分大小写。
 */
export function mockInheritanceChain(id: string): string[] {
  const seen = new Set([id.toLowerCase()]);
  const chain: string[] = [];
  let current = find(id);
  while (current !== undefined && current.inheritsFrom !== null) {
    const parent = current.inheritsFrom;
    if (seen.has(parent.toLowerCase())) break;
    seen.add(parent.toLowerCase());
    chain.push(parent);
    current = instances.find((i) => i.dto.id.toLowerCase() === parent.toLowerCase());
  }
  return chain;
}

function hold(id: string, activity: InstanceActivity, usedBy: string | null, readsOnly: boolean): MockInstanceHold {
  const key = id.toLowerCase();
  const held = holds.get(key);
  // 冲突有几处时报列表里也报的那一件，与后端同一优先级；同级时报最早占到的
  const conflicts = held === undefined ? [] : held.filter((h) => !admits(h, activity, readsOnly));
  if (conflicts.length > 0) {
    let conflict = conflicts[0];
    for (const h of conflicts) if (reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
    throw busyError(id, conflict.activity, conflict.usedBy);
  }
  const entry = { token: nextHoldToken, id, activity, usedBy, readsOnly };
  nextHoldToken += 1;
  holds.set(key, held === undefined ? [entry] : [...held, entry]);
  const ownEntry = () => {
    const list = holds.get(key);
    const found = list === undefined ? undefined : list.find((h) => h.token === entry.token);
    if (list === undefined || found === undefined) throw new Error(`mock：实例 ${id} 的这份占用（${activity}）已经放开`);
    return { list, found };
  };
  return {
    release: () => {
      const { list } = ownEntry();
      const rest = list.filter((h) => h.token !== entry.token);
      if (rest.length === 0) holds.delete(key);
      else holds.set(key, rest);
      // 占着实例时装、删的 Mod 与存档（含 Mod mock 里的改动）此刻都已落盘；实例已删掉或改了名就不在这个键下了
      const instance = instances.find((i) => i.dto.id.toLowerCase() === key);
      if (instance !== undefined) noteVersionDirData(instance);
    },
    setActivity: (next) => {
      ownEntry().found.activity = next;
    },
  };
}

/**
 * 清理不再使用的文件之前的核对，与后端 ScopedLocks::sweep 一致：游戏目录里有改 Mod、存档备份以外的占用时报
 * instance_busy，有几处时报列表里也报的那一件。
 */
export function assertMockSweepAllowed(): void {
  let conflict: { id: string; activity: InstanceActivity; usedBy: string | null } | null = null;
  for (const held of holds.values()) {
    for (const h of held) {
      if (h.activity === "modifying" || h.activity === "backing_up") continue;
      if (conflict === null || reportRank(h.activity) < reportRank(conflict.activity)) conflict = h;
    }
  }
  if (conflict !== null) throw busyError(conflict.id, conflict.activity, conflict.usedBy);
}

/** 占着实例执行 work，结束（含异步完成与失败）即放开；同步的处理函数仍同步返回。 */
export function withMockInstance<T>(id: string, activity: InstanceActivity, work: () => T): T {
  const hold = acquireMockInstance(id, activity);
  let result: T;
  try {
    result = work();
  } catch (error) {
    hold.release();
    throw error;
  }
  if (result instanceof Promise) return result.finally(() => hold.release()) as T;
  hold.release();
  return result;
}

function acquire(id: string, activity: InstanceActivity): () => void {
  const hold = acquireMockInstance(id, activity);
  return () => hold.release();
}

function dependentsOf(id: string): string[] {
  return instances.filter((i) => i.inheritsFrom === id).map((i) => i.dto.id);
}

function ensureNoDependents(id: string): void {
  const dependents = dependentsOf(id);
  if (dependents.length > 0) {
    throw new IpcError("instance_has_dependents", `实例 ${id} 被 ${dependents.join("、")} 依赖，无法重命名或删除`, { id, dependents });
  }
}

/**
 * 隔离生效值，与后端 is_isolated 同一顺序：版本目录的 mods 或 saves 里有内容就强制隔离；其次实例覆盖；跟随全局时按模拟配置里的
 * 全局档位，与后端 policy_isolates 同一张表：装了任一加载器（OptiFine、LiteLoader 也算）为模组版本，不是正式版为非正式版。
 */
function isolatedOf(instance: MockInstance): boolean {
  if (instance.versionDirData) return true;
  const { isolation } = instance.settings;
  if (isolation === "enabled") return true;
  if (isolation === "disabled") return false;
  const modded = instance.dto.loaders.length > 0;
  const nonRelease = !instance.dto.is_release;
  const policy = (configHandlers.get_config({}) as ConfigDto).isolation_policy;
  switch (policy) {
    case "disabled":
      return false;
    case "mod_loaders_only":
      return modded;
    case "non_release_only":
      return nonRelease;
    case "mod_loaders_and_non_release":
      return modded || nonRelease;
    case "all":
      return true;
  }
}

/** 隔离时实例的 Mod 与存档都在版本目录里，按此刻有没有重记 versionDirData；不隔离时动的是共用目录，版本目录原样。 */
function noteVersionDirData(instance: MockInstance): void {
  if (!isolatedOf(instance)) return;
  instance.versionDirData = mockModFileCount(instance.dto.id) > 0 || instance.content.worlds.length > 0;
}

/** 指定版本目录的 mods、saves 里有没有内容；给 false 即实例的 Mod 与存档都放在共用的 .minecraft 里，关掉隔离不再被强制隔离挡住。 */
export function setMockVersionDirData(id: string, has: boolean): void {
  requireInstance(id).versionDirData = has;
}

/** 与后端一致：没有继承别的版本、或隔离的实例，名字落在启动时交给 Java 的路径上；损坏的不算。 */
function nameOnJavaPathOf(instance: MockInstance): boolean {
  return instance.dto.status === "ready" && (instance.inheritsFrom === null || isolatedOf(instance));
}

/** 同一输入得同一串 length 位小写十六进制：每 8 位一轮 FNV-1a，各轮只靠输入前缀的轮次区分。 */
function stableHex(text: string, length: number): string {
  let out = "";
  for (let round = 0; out.length < length; round++) {
    let hash = 0x811c9dc5;
    for (const ch of `${round}:${text}`) {
      hash ^= ch.codePointAt(0) as number;
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    out += hash.toString(16).padStart(8, "0");
  }
  return out.slice(0, length);
}

/**
 * 卡面图片的取图键：文件不在盘上（没导入过、被换掉清理了、被手动删了）为 null，与后端列实例时的登记一致。
 * 后端的键是图片路径的 SHA-1；mock 没有真实路径，按实例与文件名给出同样形状（40 位小写十六进制）的确定性键，换名即换键。
 */
function coverImageKey(instance: MockInstance, file: string | null): string | null {
  if (file === null || !instance.coverFiles.includes(file)) return null;
  return stableHex(`${instance.dto.id}/${file}`, 40);
}

function toDto(instance: MockInstance): InstanceDto {
  const playError = mockPlayRecordsError();
  const play = playError === null ? mockPlaySummary(instance.dto.id) : null;
  const ready = instance.dto.status === "ready";
  const crash = mockCrashReport(instance.dto.id);
  const refusal = instance.dto.status === "broken" ? mockRepairRefusal(instance) : null;
  return {
    ...instance.dto,
    description: instance.settings.description,
    cover: instance.settings.cover,
    cover_image: coverImageKey(instance, instance.settings.cover_image),
    // 假数据不解码图片，取不出主色调：卡面照旧按方块的色调画
    cover_image_hue: null,
    background: instance.settings.background,
    background_image: coverImageKey(instance, instance.settings.background_image),
    memory_mb: instance.settings.memory_mb,
    isolation: instance.settings.isolation,
    // 与 list_mods 数的是同一份文件表，两边不会对不上。
    mod_count: ready ? mockModFileCount(instance.dto.id) : null,
    world_count: ready ? instance.content.worlds.length : null,
    // 数的是 list_instance_content 给出的同一份资源包表，概览按它占位的行数与读到之后的行数对得上
    resource_pack_count: ready ? instance.content.resource_packs.length : null,
    isolated: ready ? isolatedOf(instance) : null,
    name_on_java_path: nameOnJavaPathOf(instance),
    modpack: instance.modpack,
    modpack_error: null,
    signed_pack: instance.signedPack ?? false,
    last_crash_at: crash === null ? null : crash.at,
    last_crash_error: null,
    // 与后端一样只对版本 JSON 不可用的实例下结论：版本 JSON 还在的整合包半成品补全也会拒，由前端按未完成标记认出
    unrepairable: refusal === null ? null : refusal.unrepairable,
    activity: activityOf(instance.dto.id),
    used_by: usedByOf(instance.dto.id),
    base_busy: ready ? baseBusyOf(instance.dto.id) : null,
    playtime_min: playError !== null ? null : play === null ? 0 : play.playtime_min,
    last_played_at: play === null ? null : play.last_played_at,
    play_error: playError,
    dir_error: null,
  };
}

/** 版本 JSON 可用的实例的游戏版本与加载器；不存在或损坏为 null（后端对这样的实例报 version_not_installed）。 */
export function mockInstanceFacts(id: string): { mc_version: string; loaders: string[] } | null {
  const found = find(id);
  if (found === undefined || found.dto.status !== "ready" || found.dto.mc_version === null) return null;
  return { mc_version: found.dto.mc_version, loaders: found.dto.loaders.map((l) => l.kind) };
}

/** 实例导入时记下的整合包；手动新建的实例为 null。实例不存在时调用是用法错误。 */
export function mockInstanceModpack(id: string): InstanceModpackDto | null {
  const found = find(id);
  if (found === undefined) throw new Error(`mock 实例 ${id} 不存在`);
  return found.modpack;
}

/**
 * 整合包就地更新、回到上一版之后实例换成另一个整合包版本：整合包记录与游戏版本、加载器一起换，与后端同时改写 modpack.json
 * 与实例版本 JSON 一致；带加载器的照旧继承那个原版。整合包的版本号只经这里改。
 */
export function setMockInstanceModpack(id: string, modpack: InstanceModpackDto, runtime: { mcVersion: string; loader: { kind: LoaderChoice; version: string } | null }): void {
  const instance = requireInstance(id);
  instance.modpack = { ...modpack };
  instance.dto = { ...instance.dto, mc_version: runtime.mcVersion, loaders: runtime.loader === null ? [] : [{ ...runtime.loader }], quick_play: quickPlayOf(runtime.mcVersion) };
  instance.inheritsFrom = runtime.loader === null ? null : runtime.mcVersion;
}

/** 别的领域 mock 新建出的实例（整合包导入）记进实例列表，与后端「导入后 list_instances 能看到」一致。 */
export function addMockInstance(
  id: string,
  mcVersion: string,
  loader: InstanceDto["loaders"][number] | null,
  modpack: InstanceModpackDto | null,
  signedPack = false,
): void {
  if (find(id) !== undefined) throw new Error(`mock 实例 ${id} 已存在`);
  // 与新建一样，不继承已经不在的同名旧实例留下的记录。
  forgetMockLaunchRecords(id);
  instances.push({
    dto: readyDto(id, mcVersion, loader === null ? [] : [loader], 21, Date.now()),
    // 整合包导入的实例强制隔离，与后端写入的实例设置一致。
    settings: { ...defaultSettings(), isolation: "enabled" },
    modpack,
    signedPack,
    // 与后端一样，带加载器的实例 JSON 继承原版：启动、补全它都要连带占住原版，原版也因此不能删、不能改名
    inheritsFrom: loader === null ? null : mcVersion,
    content: emptyContent(),
    sizeBytes: 0,
    fileCount: 0,
    coverFiles: [],
    misnamedJson: null,
    // 整合包的 Mod 随后放进来，导入放开实例时记下
    versionDirData: false,
  });
}

export function setMockInstanceSignedPack(id: string, signedPack: boolean): void {
  requireInstance(id).signedPack = signedPack;
}

/** 模拟加载器自带的库被删后补全失败：留下与后端同形的未完成标记。 */
export function loseMockLoaderLibrary(id: string, fileName: string): void {
  const message = `加载器自带的库 ${fileName} 缺失或已损坏。该库只能由加载器安装器生成，需要重新安装加载器`;
  requireInstance(id).dto.incomplete = { kind: "repair", outcome: "failed", started_at: Date.now(), spec: null, error: { code: "loader_library_missing", message } };
}

/** 模拟卡面图片在启动器外被删：设置照旧引用它，列表里的取图键变成 null。 */
export function loseMockCoverImage(id: string, file: string): void {
  const instance = requireInstance(id);
  if (!instance.coverFiles.includes(file)) throw new Error(`mock 实例 ${id} 的卡面图片目录里没有 ${file}`);
  instance.coverFiles = instance.coverFiles.filter((f) => f !== file);
}

/** 给实例加一个空存档（模拟游戏里新建的）。 */
export function addMockWorld(id: string, world: string): void {
  const instance = requireInstance(id);
  const created: WorldDto = { dir_name: world, level_status: "ok", level_error: null, name: world, mode: "survival", last_played: Date.now(), game_version: null, size_bytes: 10 * MB, modified_at: Date.now() };
  instance.content.worlds = [...instance.content.worlds, created];
  noteVersionDirData(instance);
}

/** 别的领域 mock 要求实例存在时用：id 不安全报 invalid_argument，不存在报 version_not_installed，与后端同形。 */
export function requireMockInstanceId(id: string): void {
  requireInstance(id);
}

/** 实例版本的直达能力，与 list_instances 给的同一份；实例不存在报 version_not_installed，与后端启动时一致。 */
export function mockInstanceQuickPlay(id: string): InstanceDto["quick_play"] {
  return requireInstance(id).dto.quick_play;
}

/**
 * 实例在游戏目录 gameDir 下启动时的工作目录，与后端 resolve_working_dir 同一口径：隔离时是它自己的版本目录，否则是
 * gameDir。实例不在 mock 里或版本 JSON 不可用时为 null，与列表的 isolated 同一口径：后端这时在启动前就报错，mock 不模拟
 * 这一步（状态层的测试常以只在列表覆盖里出现的实例启动），这一局不参与工作目录互斥。
 */
export function mockWorkingDir(id: string, gameDir: string): string | null {
  const instance = find(id);
  if (instance === undefined || instance.dto.status !== "ready") return null;
  return isolatedOf(instance) ? `${gameDir.replace(/[\\/]+$/, "")}/versions/${id}` : gameDir;
}

/** 实例的隔离设置改成 isolation 时的生效值，与列表的 isolated 同一口径；isolation 不给时就是当前的生效值。 */
export function mockIsolated(id: string, isolation?: IsolationOverride): boolean {
  const instance = requireInstance(id);
  return isolatedOf(isolation === undefined ? instance : { ...instance, settings: { ...instance.settings, isolation } });
}

/** 实例存档的目录名；实例不存在或损坏为 null。 */
export function mockInstanceWorlds(id: string): string[] | null {
  if (mockInstanceFacts(id) === null) return null;
  const found = find(id);
  return found === undefined ? null : found.content.worlds.map((w) => w.dir_name);
}

/** 实例内容里启用着的资源包或当前光影的文件名；与后端 selected_packs 一样只看游戏设置里指着谁。 */
export function mockSelectedPacks(id: string, type: "resource_pack" | "shader"): string[] {
  const { content } = requireInstance(id);
  return type === "resource_pack"
    ? content.resource_packs.filter((p) => p.load_order !== null).map((p) => p.file_name)
    : content.shader_packs.filter((p) => p.active).map((p) => p.file_name);
}

/**
 * 装好的资源包、光影记进实例内容，实例页的列表才看得到它（与后端读目录同一口径）。新装的还没在游戏里启用：
 * 资源包没有加载顺序、光影不是当前光影；同名文件覆盖、换下 replaced 里的旧文件时沿用原记录的启用状态（后端把游戏设置里
 * 指着旧文件的那一项改指新文件）。
 */
export function recordMockPack(id: string, type: "resource_pack" | "shader", fileName: string, sizeBytes: number, replaced: readonly string[] = []): void {
  const { content } = requireInstance(id);
  const at = Date.now();
  const outgoing = (p: { file_name: string }) => p.file_name === fileName || replaced.includes(p.file_name);
  if (type === "resource_pack") {
    const previous = content.resource_packs.find((p) => outgoing(p) && p.load_order !== null);
    const entry = { file_name: fileName, is_dir: false, size_bytes: sizeBytes, modified_at: at, load_order: previous === undefined ? null : previous.load_order };
    content.resource_packs = [...content.resource_packs.filter((p) => !outgoing(p)), entry];
  } else {
    const active = content.shader_packs.some((p) => outgoing(p) && p.active);
    const entry = { file_name: fileName, is_dir: false, size_bytes: sizeBytes, modified_at: at, active };
    content.shader_packs = [...content.shader_packs.filter((p) => !outgoing(p)), entry];
  }
}

/** 实例页「资源」标签读写的实例内容：与后端一样，版本 JSON 坏了的实例推不出工作目录。返回的是假后端里那一份，改它就是改盘。 */
export function mockPackContent(id: string): InstanceContentDto {
  const instance = requireInstance(id);
  if (instance.dto.status === "broken") throw versionJsonUnusable(instance);
  return instance.content;
}

/** 全部实例 id（含损坏的），按种子与新建的先后。 */
export function mockInstanceIds(): string[] {
  return instances.map((i) => i.dto.id);
}

/** 各实例的大小，与列表里的 size 同一份，供磁盘占用的假数据用。 */
export function mockInstanceSizes(): { id: string; bytes: number }[] {
  return instances.map((i) => ({ id: i.dto.id, bytes: i.sizeBytes }));
}

/**
 * 复制实例：实例记录、设置、存档列表与卡面图片随复制，创建时间取现在（实例库按复制时刻排序）；游玩记录与存档备份不随复制，
 * 与后端一致。Mod 一侧由 mods mock 的 cloneMockMods 另行复制。to 已存在是用法错误。
 */
export function cloneMockInstance(from: string, to: string): void {
  const source = requireInstance(from);
  if (find(to) !== undefined) throw new Error(`mock 实例 ${to} 已存在`);
  // 与新建一样，不继承已经不在的同名旧实例留下的记录
  forgetMockLaunchRecords(to);
  instances.push({
    dto: { ...structuredClone(source.dto), id: to, created_at: Date.now() },
    settings: structuredClone(source.settings),
    modpack: structuredClone(source.modpack),
    signedPack: source.signedPack,
    inheritsFrom: source.inheritsFrom,
    content: structuredClone(source.content),
    sizeBytes: source.sizeBytes,
    fileCount: source.fileCount,
    coverFiles: [...source.coverFiles],
    misnamedJson: null,
    // 版本目录整份复制，里面的 mods、saves 也在
    versionDirData: source.versionDirData,
  });
}

/**
 * 复制前的预检，复制与升级两个 mock 共用一份算法：未完成或损坏的实例给 not_ready，大小按 mock 实例记下的数据估，
 * 游戏目录所在盘的剩余空间不够（含 256 MiB 余量）给 insufficient_space。实例不存在报 version_not_installed。
 */
export function mockClonePreview(id: string): ClonePreviewWire {
  const instance = requireInstance(id);
  const blockers: ClonePreviewWire["blockers"] = [];
  const { broken_reason: broken, incomplete } = instance.dto;
  if (broken !== null) blockers.push({ kind: "not_ready", reason: broken });
  else if (incomplete !== null) blockers.push({ kind: "not_ready", reason: { kind: "incomplete", incomplete } });
  const available = freeBytesOf(mockGameDir());
  const needed = instance.sizeBytes + MOVE_MARGIN_BYTES;
  if (needed > available) blockers.push({ kind: "insufficient_space", needed, available });
  return { id, bytes: instance.sizeBytes, files: instance.fileCount, available_bytes: available, isolated: isolatedOf(instance), blockers };
}

/** 升级后实例装的是 spec：版本、加载器与直达能力跟着换，Mod 一侧记下的游戏版本与加载器同步改。实例不存在报 version_not_installed。 */
export function setMockInstanceVersion(id: string, spec: InstallSpecDto): void {
  const instance = requireInstance(id);
  if (spec.loader !== null && spec.loader_version === null) throw new Error(`mock：${spec.loader} 缺少加载器版本`);
  const loaders: InstanceDto["loaders"] = spec.loader === null ? [] : [{ kind: spec.loader, version: spec.loader_version }];
  instance.dto = { ...instance.dto, mc_version: spec.mc_version, loaders, quick_play: quickPlayOf(spec.mc_version) };
  // 与 addMockInstance 一致：带加载器的实例 JSON 继承原版
  instance.inheritsFrom = spec.loader === null ? null : spec.mc_version;
  const mods = mockModsInstance(id);
  mods.mc_version = spec.mc_version;
  mods.loaders = spec.loader === null ? [] : [spec.loader];
}

/** 实例当前装的是什么，与后端 current_install_spec 同一口径：原版只有游戏版本。版本读不出来是用法错误。 */
export function mockInstanceSpec(id: string): InstallSpecDto {
  const instance = requireInstance(id);
  const mc = instance.dto.mc_version;
  if (mc === null) throw new Error(`mock 实例 ${id} 读不出游戏版本`);
  const loader = instance.dto.loaders.find((l): l is { kind: LoaderChoice; version: string | null } => (LOADER_CHOICES as readonly string[]).includes(l.kind));
  return { mc_version: mc, loader: loader === undefined ? null : loader.kind, loader_version: loader === undefined ? null : loader.version, optifine: null };
}

function loaderChoice(raw: string): LoaderChoice {
  const choice = LOADER_CHOICES.find((c) => c === raw);
  if (choice === undefined) throw invalid("loader", "unknown", `未知加载器 ${raw}（支持 fabric/quilt/forge/neoforge）`);
  return choice;
}

function parseLoader(raw: string | null): LoaderChoice | null {
  return raw === null ? null : loaderChoice(raw);
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function stage(taskId: string, message: string): void {
  emitMockEvent(CORE_EVENT, { kind: "stage", task_id: taskId, message });
}

/**
 * 与后端 install_plan 同一份步骤表：本体、库、资源、natives、Java 与加载器自带的文件在「下载所需文件」一步里一起下；
 * Forge / NeoForge 下完排到队（同一时刻只装一个）再跑处理器，装好后照合并后的版本 JSON 再校验一遍。
 * 单独安装的 OptiFine 下完打补丁再校验；与 Forge 一起安装的在校验之后放进 mods。
 */
export function mockInstallPlan(loader: LoaderChoice | null, useTemplate: boolean, optifine = false): InstallPhase[] {
  const plan: InstallPhase[] = ["metadata", "downloads"];
  if (loader === "forge" || loader === "neoforge") plan.push("loader_queue", "loader_processors", "verify");
  else if (loader === null && optifine) plan.push("optifine_patch", "verify");
  if (loader !== null && optifine) plan.push("optifine_download");
  if (useTemplate) plan.push("template");
  return plan;
}

/** 只补全、不重装时的步骤表，与后端 repair_instance 的 Complete 一致。 */
const MOCK_COMPLETE_PLAN: readonly InstallPhase[] = ["downloads"];

export function phase(taskId: string, plan: readonly InstallPhase[], key: InstallPhase): void {
  const index = plan.indexOf(key);
  if (index === -1) throw new Error(`步骤 ${key} 不在这次的步骤表 ${plan.join()} 里`);
  emitMockEvent(CORE_EVENT, { kind: "phase", task_id: taskId, plan: [...plan], index });
}

/** 假后端只在「下载所需文件」那一步真的推下载进度，之后各步（模板除外，它跟着套模板报）接着报出来，进度条照样按步走。 */
export function phasesAfterDownloads(taskId: string, plan: readonly InstallPhase[]): void {
  for (const key of plan.slice(plan.indexOf("downloads") + 1)) if (key !== "template") phase(taskId, plan, key);
}

/** 合并下载里先后认下的一份文件，如先认下的库与 Mod、后加上的资源。 */
export interface MockDownloadPart {
  files: number;
  bytes: number;
}

/** 合并下载在一次命令里的批次号：安装只有「下载所需文件」这一批。 */
export const MOCK_DOWNLOAD_BATCH = 0;

/**
 * 一批合并的假下载：各份文件按顺序在进度推进途中认下，总量随之变大，总时长与 fakeDownload 一样。
 * 与后端一样每条快照带同一个批次号，前端靠它把总量变大的快照认作同一批。
 */
export async function fakeGroupedDownload(taskId: string, parts: readonly MockDownloadPart[]): Promise<void> {
  if (parts.length === 0) throw new Error("合并下载至少要有一份文件");
  const allFiles = parts.reduce((sum, p) => sum + p.files, 0);
  const allBytes = parts.reduce((sum, p) => sum + p.bytes, 0);
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await sleep(MOCK_STEP_MS);
    await untilMockTaskResumed(taskId);
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    const known = parts.slice(0, 1 + Math.floor(((step - 1) * parts.length) / MOCK_INSTALL_STEPS));
    const total = known.reduce((sum, p) => sum + p.files, 0);
    const totalBytes = known.reduce((sum, p) => sum + p.bytes, 0);
    const bytes = Math.min(totalBytes, Math.round((allBytes * step) / MOCK_INSTALL_STEPS));
    emitMockEvent(CORE_EVENT, {
      kind: "download",
      task_id: taskId,
      batch: MOCK_DOWNLOAD_BATCH,
      total,
      finished: Math.min(total, Math.round((allFiles * step) / MOCK_INSTALL_STEPS)),
      bytes,
      total_bytes: totalBytes,
      transferred: bytes,
      speed: Math.round(allBytes / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000)),
    });
  }
}

/** 先认下库再加上资源的一批：files 个文件、每个 bytesPerFile 字节，约七成是库。 */
export function mockLibrariesThenAssets(files: number, bytesPerFile: number): MockDownloadPart[] {
  const libraries = Math.round(files * 0.7);
  return [
    { files: libraries, bytes: libraries * bytesPerFile },
    { files: files - libraries, bytes: (files - libraries) * bytesPerFile },
  ];
}

/** 一段假下载：逐步推进度，暂停着就停在两步之间，期间被取消即以 cancelled 拒绝。 */
export async function fakeDownload(taskId: string, files: number, bytesPerFile: number): Promise<void> {
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await sleep(MOCK_STEP_MS);
    await untilMockTaskResumed(taskId);
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    const finished = Math.round((files * step) / MOCK_INSTALL_STEPS);
    emitMockEvent(CORE_EVENT, {
      kind: "download",
      task_id: taskId,
      total: files,
      finished,
      bytes: finished * bytesPerFile,
      total_bytes: files * bytesPerFile,
      transferred: finished * bytesPerFile,
      speed: Math.round((files * bytesPerFile) / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000)),
    });
  }
}

// ---------------------------------------------------------------- 设置校验（与后端逐项一致）

const SETTINGS_KEYS = ["description", "cover", "cover_image", "background", "background_image", "isolation", "memory_mb", "java", "jvm_args", "resolution", "fullscreen"] as const;

function malformed(message: string): IpcError {
  return invalid("settings", "malformed", `实例设置格式无效：${message}`);
}

function parseSettings(raw: unknown): InstanceSettingsDto {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw malformed("应为对象");
  const s = raw as Record<string, unknown>;
  const unknown = Object.keys(s).find((k) => !(SETTINGS_KEYS as readonly string[]).includes(k));
  if (unknown !== undefined) throw malformed(`无法识别的字段 ${unknown}`);
  const nullableString = (key: string): string | null => {
    const v = s[key];
    if (v === null || v === undefined) return null;
    if (typeof v !== "string") throw malformed(`${key} 应为字符串或 null`);
    return v;
  };
  const isolation = s.isolation;
  if (isolation !== "follow_global" && isolation !== "enabled" && isolation !== "disabled") throw malformed("isolation 取值无效");
  const background = s.background;
  if (background !== "follow" && background !== "art" && background !== "texture" && background !== "image") throw malformed("background 取值无效");
  const memory = s.memory_mb;
  if (memory !== null && memory !== undefined && (typeof memory !== "number" || !Number.isInteger(memory) || memory < 0)) {
    throw malformed("memory_mb 应为非负整数或 null");
  }
  if (typeof s.java !== "string") throw malformed("缺少 java");
  if (typeof s.jvm_args !== "string") throw malformed("缺少 jvm_args");
  if (typeof s.fullscreen !== "boolean") throw malformed("缺少 fullscreen");
  const resolution = s.resolution as Record<string, unknown> | null | undefined;
  if (
    typeof resolution !== "object" ||
    resolution === null ||
    !Number.isInteger(resolution.width) ||
    !Number.isInteger(resolution.height) ||
    (resolution.width as number) < 0 ||
    (resolution.height as number) < 0
  ) {
    throw malformed("resolution 应为 { width, height } 非负整数");
  }
  return {
    description: nullableString("description"),
    cover: nullableString("cover"),
    cover_image: nullableString("cover_image"),
    background,
    background_image: nullableString("background_image"),
    isolation,
    // 与后端 serde 一致：Option 字段缺省即 null。
    memory_mb: typeof memory === "number" ? memory : null,
    java: s.java,
    jvm_args: s.jvm_args,
    resolution: { width: resolution.width as number, height: resolution.height as number },
    fullscreen: s.fullscreen,
  };
}

function validateSettings(s: InstanceSettingsDto): void {
  const violation = (field: string, reason: string) =>
    new IpcError("invalid_argument", `实例设置的 ${field} 不合法：${reason}`, { field, reason });
  if (s.description !== null && s.description.trim() === "") throw violation("description", "没有介绍时应为 null，而不是空字符串");
  if (s.cover !== null && !/^[a-z0-9_]{1,64}$/.test(s.cover)) {
    throw violation("cover", `封面预设 id 只能由小写字母、数字与下划线组成（1 到 64 个）：${JSON.stringify(s.cover)}`);
  }
  if (s.cover_image !== null && !COVER_IMAGE_NAME.block.test(s.cover_image)) {
    throw violation("cover_image", `封面方块图片应形如 block-<16 位十六进制>.png：${JSON.stringify(s.cover_image)}`);
  }
  if (s.background_image !== null && !COVER_IMAGE_NAME.background.test(s.background_image)) {
    throw violation("background_image", `卡面背景图片应形如 background-<16 位十六进制>.png 或 .jpg：${JSON.stringify(s.background_image)}`);
  }
  if (s.background === "image" && s.background_image === null) throw violation("background", "背景设为图片时 background_image 不能为空");
  if (s.memory_mb !== null && (s.memory_mb < 1024 || s.memory_mb % 512 !== 0)) {
    throw violation("memory_mb", `内存至少 1024 MB 且为 512 的整数倍，收到 ${s.memory_mb}`);
  }
  if (s.java !== "auto" && !/^([A-Za-z]:[\\/]|\\\\)/.test(s.java)) {
    throw violation("java", `Java 应为 "auto" 或 java 可执行文件的绝对路径，收到 ${s.java}`);
  }
  const { width, height } = s.resolution;
  if (width < 320 || width > 7680 || height < 240 || height > 4320) {
    throw violation("resolution", `宽应在 320-7680、高应在 240-4320 之间，收到 ${width}×${height}`);
  }
}

// ---------------------------------------------------------------- 启动前后命令（与后端逐项一致）

const HOOKS_KEYS = ["pre_launch", "wait_pre_launch", "post_exit", "env"] as const;

function defaultHooks(): LaunchHooksDto {
  return { pre_launch: null, wait_pre_launch: true, post_exit: null, env: [] };
}

function parseHooks(raw: unknown): LaunchHooksDto {
  const malformedHooks = (message: string) => invalid("hooks", "malformed", `启动前后命令格式无效：${message}`);
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw malformedHooks("应为对象");
  const h = raw as Record<string, unknown>;
  const unknown = Object.keys(h).find((k) => !(HOOKS_KEYS as readonly string[]).includes(k));
  if (unknown !== undefined) throw malformedHooks(`无法识别的字段 ${unknown}`);
  const command = (key: "pre_launch" | "post_exit"): string | null => {
    const v = h[key];
    if (v === null) return null;
    if (typeof v !== "string") throw malformedHooks(`${key} 应为字符串或 null`);
    return v;
  };
  if (typeof h.wait_pre_launch !== "boolean") throw malformedHooks("缺少 wait_pre_launch");
  if (!Array.isArray(h.env)) throw malformedHooks("缺少 env");
  const env = h.env.map((item: unknown) => {
    if (typeof item !== "object" || item === null) throw malformedHooks("env 的每一项应为对象");
    const { name, value, ...rest } = item as Record<string, unknown>;
    if (typeof name !== "string" || typeof value !== "string" || Object.keys(rest).length > 0) throw malformedHooks("env 的每一项应为 { name, value }");
    return { name, value };
  });
  return { pre_launch: command("pre_launch"), wait_pre_launch: h.wait_pre_launch, post_exit: command("post_exit"), env };
}

function validateHooks(hooks: LaunchHooksDto): void {
  const violation = (field: string, reason: string) => new IpcError("invalid_argument", `启动前后命令的 ${field} 不合法：${reason}`, { field, reason });
  for (const field of ["pre_launch", "post_exit"] as const) {
    const command = hooks[field];
    if (command === null) continue;
    if (command.trim() === "") throw violation(field, "没有命令时应为 null，而不是空字符串");
    if (/[\r\n\0]/.test(command)) throw violation(field, "命令只能有一行");
  }
  hooks.env.forEach((v, index) => {
    const n = index + 1;
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(v.name)) throw violation("env", `第 ${n} 个变量名 ${JSON.stringify(v.name)} 无效：只能由字母、数字与下划线组成，且不能以数字开头`);
    if (RESERVED_ENV_NAMES.some((reserved) => reserved === v.name.toUpperCase())) throw violation("env", `第 ${n} 个变量 ${v.name} 由启动器管理，不能自行设置`);
    if (hooks.env.slice(0, index).some((e) => e.name.toUpperCase() === v.name.toUpperCase())) throw violation("env", `第 ${n} 个变量 ${v.name} 与前面的变量重名`);
    if (/[\r\n\0]/.test(v.value)) throw violation("env", `第 ${n} 个变量 ${v.name} 的值只能有一行`);
  });
}

// ---------------------------------------------------------------- 卡面图片

/** 与后端 CoverImageSlot::accepts 一致：前缀 + 16 位小写十六进制 + 这个位置认的扩展名，同时挡住路径穿越。 */
const COVER_IMAGE_NAME: Record<CoverImageSlotDto, RegExp> = {
  background: /^background-[0-9a-f]{16}\.(png|jpg)$/,
  block: /^block-[0-9a-f]{16}\.png$/,
};

/**
 * 原图扩展名 -> 背景存下的格式。后端按文件头认图、按有没有透明决定存 JPEG 还是 PNG；mock 读不了文件，
 * 按扩展名代替：JPEG 本来就不透明，PNG 与 WebP 可能带透明。方块一律存 PNG。
 */
const COVER_IMAGE_SOURCES: Readonly<Record<string, "png" | "jpg">> = { png: "png", jpg: "jpg", jpeg: "jpg", webp: "png" };

/** 与后端把 slot 解成 CoverImageSlot 一致：不认识的位置报 invalid_argument，detail.field 为 slot。 */
function coverSlot(raw: string): CoverImageSlotDto {
  if (raw !== "background" && raw !== "block") throw invalid("slot", "unknown", `无法识别的卡面图片位置：${raw}`);
  return raw;
}

/** 落下一份设置，并像后端保存后那样清掉卡面图片目录里不再被引用的文件。 */
function commitSettings(instance: MockInstance, settings: InstanceSettingsDto): void {
  instance.settings = settings;
  instance.coverFiles = instance.coverFiles.filter((f) => f === settings.cover_image || f === settings.background_image);
}

/**
 * 与后端同序：先认位置，再认绝对路径，然后占住实例（改名、删除、新建、补全进行中报 instance_busy）、认实例，最后才认图
 * （扩展名代替文件头）。文件名的哈希段由位置与原图路径推出（后端取内容哈希），同一张图重复导入得同一个名字。
 */
function importCoverImage(args: MockArgs): InstanceSettingsDto {
  const id = str(args, "id");
  const slot = coverSlot(str(args, "slot"));
  const path = str(args, "path");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) throw invalid("path", "not_absolute", `图片路径须是绝对路径：${path}`);
  return withMockInstance(id, "modifying", () => {
    const instance = requireInstance(id);
    const dot = path.lastIndexOf(".");
    const ext = dot < 0 ? "" : path.slice(dot + 1).toLowerCase();
    const stored = Object.hasOwn(COVER_IMAGE_SOURCES, ext) ? COVER_IMAGE_SOURCES[ext] : null;
    if (stored === null) throw invalid("path", "unsupported_format", `只支持 PNG、JPEG、WebP 图片：${path}`);
    const hash = stableHex(`${slot}:${path}`, 16);
    const file = slot === "block" ? `block-${hash}.png` : `background-${hash}.${stored}`;
    const settings: InstanceSettingsDto =
      slot === "block" ? { ...instance.settings, cover_image: file } : { ...instance.settings, background: "image", background_image: file };
    if (!instance.coverFiles.includes(file)) instance.coverFiles = [...instance.coverFiles, file];
    commitSettings(instance, settings);
    return settings;
  });
}

// ---------------------------------------------------------------- 命令

function manifestDto(): ManifestWire {
  const versions: ManifestVersionDto[] = MANIFEST.map((v, i) => ({
    id: v.id,
    release_type: v.type,
    release_time: new Date(Date.UTC(2024, 7, 8) - i * 90 * DAY).toISOString(),
    loaders: [...v.loaders],
  }));
  return {
    latest: { release: "1.21.1", snapshot: "24w14a" },
    versions,
    loader_errors: [],
    stale_since: null,
    fetch_error: null,
  };
}

// ---------------------------------------------------------------- 默认设置

function templateInfo(): TemplateInfoDto {
  const enabled = mockNewInstanceTemplate();
  if (template === null) return { present: false, files: [], source_instance: null, saved_at: null, enabled };
  return { present: template.files.length > 0, files: template.files, source_instance: template.source_instance, saved_at: template.saved_at, enabled };
}

/** 与后端同一个判断顺序：配置开关、模板是否为空、新实例是否隔离（不隔离的共用游戏目录根下的设置，一个文件都不碰）。 */
function applyTemplate(instance: MockInstance): TemplateOutcomeDto {
  if (!mockNewInstanceTemplate()) return { status: "skipped", reason: "disabled" };
  if (template === null || template.files.length === 0) return { status: "skipped", reason: "empty" };
  if (!isolatedOf(instance)) return { status: "skipped", reason: "shared_working_dir" };
  // 新建的实例目录里还没有任何设置文件：模板里的全都补上
  return { status: "applied", copied: template.files.map((f) => f.name), kept: [], left_to_mods: [] };
}

const TEMPLATE_SKIP_STAGE: Record<Extract<TemplateOutcomeDto, { status: "skipped" }>["reason"], string> = {
  disabled: "新建实例时沿用默认设置已在「设置 · 游戏」中关闭",
  empty: "暂无默认设置",
  shared_working_dir: "此实例与其他未隔离的实例共用 .minecraft 中的设置",
};

function templateStage(outcome: TemplateOutcomeDto): string {
  if (outcome.status === "skipped") return `未沿用默认设置：${TEMPLATE_SKIP_STAGE[outcome.reason]}`;
  const kept = outcome.kept.length === 0 ? "" : `（保留已有的 ${outcome.kept.join("、")}）`;
  return `沿用默认设置：补充 ${outcome.copied.join("、")}${kept}`;
}

/** useTemplate 与后端的 Option<bool> 形参一致：缺省等于 false，给了就必须是布尔。 */
function useTemplateArg(args: MockArgs): boolean {
  const value = args.useTemplate;
  if (value === undefined || value === null) return false;
  if (typeof value !== "boolean") throw invalid("useTemplate", "type", `useTemplate 应为布尔值：${JSON.stringify(value)}`);
  return value;
}

async function installVersion(args: MockArgs): Promise<InstallResultDto> {
  const taskId = str(args, "taskId");
  const mcVersion = str(args, "id");
  const loader = parseLoader(optStr(args, "loader"));
  const loaderVersionArg = optStr(args, "loaderVersion");
  const name = str(args, "targetName");
  const useTemplate = useTemplateArg(args);
  const optifine = optStr(args, "optifine");
  if ((loader === "forge" || loader === "neoforge") && loaderVersionArg === null) {
    throw new IpcError("loader_version_not_found", `${LOADER_NAMES[loader]} 暂无适用于 ${mcVersion} 的可用 loader 版本`);
  }
  if (optifine !== null && loader !== null && loader !== "forge") {
    throw new IpcError("install_failed", `OptiFine 无法与 ${LOADER_NAMES[loader]} 一起安装，只能单独安装或与 Forge 一起安装`);
  }
  if (optifine !== null) {
    const build = mockOptiFineBuilds(mcVersion, loader === "forge" ? loaderVersionArg : null).find((b) => b.edition === optifine);
    if (build === undefined) throw new IpcError("install_failed", `未找到适用于 Minecraft ${mcVersion} 的 OptiFine ${optifine}`);
    if (build.forge_fit !== null && build.forge_fit !== "fits") throw new IpcError("install_failed", `OptiFine ${optifine} 不支持 Forge ${String(loaderVersionArg)}`);
  }
  ensureMockGameDir(args, "install_version");
  checkMockName(name, null, null);
  const release = acquire(name, "installing");
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  const createdAt = Date.now();
  const incomplete: IncompleteDto = {
    kind: "install",
    outcome: "pending",
    started_at: createdAt,
    spec: { mc_version: mcVersion, loader, loader_version: loaderVersionArg, optifine },
    error: null,
  };
  const instance: MockInstance = {
    dto: {
      id: name,
      status: "broken",
      broken_reason: { kind: "missing_json" },
      mc_version: null,
      loaders: [],
      release_type: null,
      is_release: false,
      java_major: null,
      quick_play: null,
      settings_error: null,
      incomplete,
      created_at: createdAt,
    },
    settings: defaultSettings(),
    modpack: null,
    inheritsFrom: null,
    content: emptyContent(),
    sizeBytes: 0,
    fileCount: 0,
    coverFiles: [],
    misnamedJson: null,
    versionDirData: false,
  };
  instances.push(instance);
  // 与后端一样，名字下还留着的记录属于已经不在的同名旧实例（浏览器里刷新后游玩记录重新播种就会这样），新实例从零开始；
  // 会话日志与崩溃报告在后端存于实例目录，新目录里本来就没有。
  forgetMockLaunchRecords(name);
  const plan = mockInstallPlan(loader, useTemplate, optifine !== null);
  try {
    if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
    phase(taskId, plan, "metadata");
    stage(taskId, `查找原版 ${mcVersion}`);
    await sleep(MOCK_STEP_MS);
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    let loaderVersion: string | null = null;
    if (loader) {
      const available = LOADER_VERSIONS[`${loader}:${mcVersion}`] ?? [];
      // 没给版本号时与后端一样取推荐版：最新稳定版，没有稳定版取最新的。
      const recommended = available.find((v) => v.stable) ?? available[0];
      loaderVersion = loaderVersionArg !== null ? loaderVersionArg : recommended ? recommended.version : null;
      if (loaderVersion === null || !available.some((v) => v.version === loaderVersion)) {
        throw new IpcError("loader_version_not_found", `${LOADER_NAMES[loader]} 暂无适用于 ${mcVersion} 的可用 loader 版本`);
      }
      stage(taskId, `获取 ${LOADER_NAMES[loader]} 加载器信息`);
    }
    stage(taskId, "补全库、资源与 natives");
    phase(taskId, plan, "downloads");
    await fakeGroupedDownload(taskId, mockLibrariesThenAssets(40, 512 * 1024));
    phasesAfterDownloads(taskId, plan);
    // 单独安装的 OptiFine 与加载器并列认出；与 Forge 一起安装的只是 mods 里的一个 Mod
    const loaders: InstanceDto["loaders"] =
      loader && loaderVersion ? [{ kind: loader, version: loaderVersion }] : optifine !== null ? [{ kind: "optifine", version: `${mcVersion}_${optifine}` }] : [];
    instance.dto = {
      ...readyDto(name, mcVersion, loaders, entry.java, createdAt),
      release_type: entry.type,
      is_release: entry.type === "release",
    };
    instance.sizeBytes = 40 * 512 * 1024;
    instance.fileCount = 40;
    // 与后端一样在补全之后、首次启动之前套模板：判断隔离要用到装好后才知道的版本类型
    if (useTemplate) phase(taskId, plan, "template");
    const templateOutcome = useTemplate ? applyTemplate(instance) : null;
    if (templateOutcome !== null) stage(taskId, templateStage(templateOutcome));
    stage(taskId, `实例 ${name} 安装完成：库 40 / 资源 0 / natives 0`);
    return {
      id: name,
      mc_version: mcVersion,
      loader: loader && loaderVersion ? { kind: loader, version: loaderVersion } : null,
      libraries: 40,
      assets: 0,
      natives: 0,
      template: templateOutcome,
    };
  } catch (error) {
    if (error instanceof IpcError && error.code === "cancelled") {
      instances = instances.filter((i) => i !== instance);
      // 与后端一样，目录删掉之后一并去掉配置里对这个名字的引用：新建入队时前端就把它设成了当前实例
      pins = pins.filter((pin) => pin !== name);
      forgetMockPinnedInstance(name);
      followMockSelection(name, null);
    } else if (error instanceof IpcError) {
      instance.dto.incomplete = { ...incomplete, outcome: "failed", error: { code: error.code, message: error.message } };
    }
    throw error;
  } finally {
    endMockTask(taskId);
    release();
  }
}

/** reinstallLoader 与后端的 Option<bool> 形参一致：缺省等于 false，给了就必须是布尔。 */
function reinstallLoaderArg(args: MockArgs): boolean {
  const value = args.reinstallLoader;
  if (value === undefined) return false;
  if (typeof value !== "boolean") throw invalid("reinstallLoader", "type", `reinstallLoader 应为布尔值：${JSON.stringify(value)}`);
  return value;
}

/** 补全或重新安装加载器被拒：reason 进 detail，message 是错误消息里接在后面的中文原文。 */
interface MockRefusal {
  reason: RepairRefusalDto;
  message: string;
}

const repairRefused = (id: string, refusal: MockRefusal): IpcError => new IpcError("instance_failed", `实例 ${id} 无法补全：${refusal.message}`, { id, reason: refusal.reason });

/** 能原样装回的加载器，与后端 reinstallable_optifine、reinstallable_loader 同一套判定：单独安装的 OptiFine 正式版装回同一版；装不回时给原因。 */
function reinstallableMockLoader(loaders: InstanceDto["loaders"]): { kind: LoaderChoice | "optifine"; version: string } | MockRefusal {
  const only = loaders.length === 1 ? loaders[0] : undefined;
  if (only !== undefined && only.kind === "optifine" && only.version !== null && /^[^_]+_HD_U_[A-Za-z0-9.]+$/.test(only.version)) return { kind: "optifine", version: only.version };
  const external = loaders.find((l) => l.kind === "optifine" || l.kind === "liteloader");
  if (external !== undefined) {
    const loader = external.kind === "optifine" ? "OptiFine" : "LiteLoader";
    return { reason: { kind: "external_loader", loader }, message: `已安装 ${loader}。重新安装只支持 Fabric、Quilt、Forge、NeoForge 与单独安装的 OptiFine 正式版，该加载器将丢失` };
  }
  const primary = (["neoforge", "forge", "fabric", "quilt"] as const).flatMap((kind) => {
    const found = loaders.find((l) => l.kind === kind);
    return found === undefined ? [] : [{ kind, version: found.version }];
  })[0];
  if (primary === undefined) return { reason: { kind: "no_loader" }, message: "未安装加载器，无需重新安装" };
  if (primary.version === null) {
    const loader = LOADER_NAMES[primary.kind];
    return { reason: { kind: "loader_version", loader }, message: `无法读取 ${loader} 的版本号，不能按原样重新安装` };
  }
  return { kind: primary.kind, version: primary.version };
}

/** 重新安装加载器要装回的内容，与后端 loader_reinstall_request 一致，定不出来时报同样的不可补全。 */
function mockLoaderReinstallSpec(instance: MockInstance): NonNullable<IncompleteDto["spec"]> {
  const { id, loaders, mc_version: mcVersion } = instance.dto;
  const loader = reinstallableMockLoader(loaders);
  if ("reason" in loader) throw repairRefused(id, loader);
  if (mcVersion === null) throw repairRefused(id, { reason: { kind: "game_version" }, message: "无法读取游戏版本号，不能按原样重新安装" });
  // 单独安装的 OptiFine 没有加载器，记下的是版本 JSON 里 `1.20.1_HD_U_I6` 的 `HD_U_I6` 一段
  if (loader.kind === "optifine") return { mc_version: mcVersion, loader: null, loader_version: null, optifine: loader.version.slice(loader.version.indexOf("_") + 1) };
  return { mc_version: mcVersion, loader: loader.kind, loader_version: loader.version, optifine: null };
}

/** 与后端 broken_reason_text 同文：错误消息是中文原文。 */
export function brokenMessage(reason: BrokenReasonDto): string {
  switch (reason.kind) {
    case "missing_json":
      return "缺少版本 JSON";
    case "parse":
      return `版本 JSON 损坏：${reason.message}`;
    case "unreadable":
      return `无法读取版本 JSON：${reason.message}`;
  }
}

/** 「实例需要先修复」的错误消息里接在后面的原因。 */
export function notReadyMessage(reason: NotReadyReasonDto): string {
  return reason.kind === "incomplete" ? "实例未完成安装" : brokenMessage(reason);
}

function brokenReasonOf(instance: MockInstance): BrokenReasonDto {
  const reason = instance.dto.broken_reason;
  if (reason === null) throw new Error(`mock 实例 ${instance.dto.id} 标为损坏却没有原因`);
  return reason;
}

/** 要从版本 JSON 推出工作目录的操作遇上损坏的实例时报的错，与后端同文。 */
function versionJsonUnusable(instance: MockInstance): IpcError {
  const { id } = instance.dto;
  const reason = brokenMessage(brokenReasonOf(instance));
  return new IpcError("instance_failed", `实例 ${id} 的版本 JSON 不可用：${reason}`, { id, reason });
}

/** 补全会以 instance_failed 拒绝时的判定（列实例给的 unrepairable）与错误消息里的原因。 */
interface MockRepairRefusal {
  message: string;
  unrepairable: UnrepairableDto;
}

/**
 * 补全会以 instance_failed 拒绝时的判定；修得好为 null。列实例给的判定与补全的拒绝都取这一份，与后端的判定同序：
 * 先看整合包标记，再看版本 JSON 是不是读不出来（读不出来时不看记下的安装内容：照着重装最后也要把版本 JSON 写回那个读不出的
 * 位置），最后看有没有记下当初装的是什么。mock 不记安装记录，记下的安装内容只看安装标记。
 */
function mockRepairRefusal(instance: MockInstance): MockRepairRefusal | null {
  if (instance.dto.incomplete?.kind === "modpack") return { message: "整合包未导入完成，缺失的 Mod 与配置无法补全。请删除此实例后重新导入", unrepairable: { kind: "modpack" } };
  if (instance.dto.status !== "broken") return null;
  const broken = brokenReasonOf(instance);
  if (broken.kind === "unreadable") return { message: brokenMessage(broken), unrepairable: { kind: "unreadable" } };
  const marked = instance.dto.incomplete?.kind === "install" ? instance.dto.incomplete.spec : null;
  if (marked !== null) return null;
  const message = `${brokenMessage(broken)}，且未记录原先安装的内容`;
  const renameTo = broken.kind === "missing_json" ? renamableMisnamed(instance) : null;
  return {
    message: renameTo === null ? message : `${message}。目录中有名为 ${renameTo}.json 的版本文件，将实例重命名为 ${renameTo} 后即可识别`,
    unrepairable: { kind: "no_record", rename_to: renameTo },
  };
}

/** 与后端 renamable_to 一致：名字对不上的那份版本 JSON 的名字过得了这个实例改名时的校验（含与别的实例不分大小写重名）才提。 */
function renamableMisnamed(instance: MockInstance): string | null {
  if (instance.misnamedJson === null) return null;
  const { name } = instance.misnamedJson;
  const existing = instances.map((i) => i.dto.id);
  return checkInstanceName(name, existing, instance.dto.id, nameOnJavaPathOf(instance)) === null ? name : null;
}

async function repairInstance(args: MockArgs): Promise<RepairResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const reinstallLoader = reinstallLoaderArg(args);
  ensureMockGameDir(args, "repair_instance");
  const instance = requireInstance(id);
  // 与后端一样，补全期间连同继承链上的基底一起占住：补全要读写基底里的客户端 jar 与 natives。
  const repairHold = acquireMockInstanceWithBases(id, "repairing", mockInheritanceChain(id));
  const release = () => repairHold.release();
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  try {
    const refusal = mockRepairRefusal(instance);
    if (refusal !== null) throw repairRefused(id, { reason: { kind: "unrepairable", unrepairable: refusal.unrepairable, broken_reason: instance.dto.broken_reason }, message: refusal.message });
    const marked = instance.dto.incomplete?.kind === "install" ? instance.dto.incomplete.spec : null;
    // 与后端一样：上次补全败在加载器自带的库上时，不带参数的补全也走重装，否则只会原样失败；装不回的照旧补全
    const stuck = instance.dto.incomplete?.error?.code === "loader_library_missing" && !("reason" in reinstallableMockLoader(instance.dto.loaders));
    const spec = marked !== null ? marked : reinstallLoader || stuck ? mockLoaderReinstallSpec(instance) : null;
    const startedAt = Date.now();
    instance.dto.incomplete = spec
      ? { kind: "install", outcome: "pending", started_at: startedAt, spec, error: null }
      : { kind: "repair", outcome: "pending", started_at: startedAt, spec: null, error: null };
    stage(taskId, `补全实例 ${id} 的文件`);
    // 重装在后端就是走一遍新建（不套模板），步骤表也是新建那一份
    const plan = spec ? mockInstallPlan(spec.loader, false, spec.optifine !== null) : MOCK_COMPLETE_PLAN;
    for (const key of plan.slice(0, plan.indexOf("downloads") + 1)) phase(taskId, plan, key);
    try {
      await fakeGroupedDownload(taskId, mockLibrariesThenAssets(12, 256 * 1024));
    } catch (error) {
      if (error instanceof IpcError && instance.dto.incomplete) {
        const cancelled = error.code === "cancelled";
        instance.dto.incomplete = {
          ...instance.dto.incomplete,
          outcome: cancelled ? "cancelled" : "failed",
          error: cancelled ? null : { code: error.code, message: error.message },
        };
      }
      throw error;
    }
    phasesAfterDownloads(taskId, plan);
    if (spec) {
      const entry = MANIFEST.find((v) => v.id === spec.mc_version);
      if (!entry) {
        const error = new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${spec.mc_version}`);
        instance.dto.incomplete = { kind: "install", outcome: "failed", started_at: startedAt, spec, error: { code: error.code, message: error.message } };
        throw error;
      }
      // 与新建一样：单独安装的 OptiFine 与加载器并列认出；与 Forge 一起安装的只是 mods 里的一个 Mod
      const loaders: InstanceDto["loaders"] =
        spec.loader && spec.loader_version
          ? [{ kind: spec.loader, version: spec.loader_version }]
          : spec.optifine !== null
            ? [{ kind: "optifine", version: `${spec.mc_version}_${spec.optifine}` }]
            : [];
      instance.dto = readyDto(id, spec.mc_version, loaders, entry.java, instance.dto.created_at);
    }
    instance.dto.incomplete = null;
    return { reinstalled: spec !== null, libraries: 12, assets: 0, natives: 0 };
  } finally {
    endMockTask(taskId);
    release();
  }
}

// ---------------------------------------------------------------- 存档备份（与后端 world_backup 门面同一套规则）

/** 存档文件夹名与实例 id 同一套路径安全规则；不过报 invalid_argument，detail.field 为 world。 */
function worldArg(args: MockArgs): string {
  const world = str(args, "world");
  checkMockWorldName(world);
  return world;
}

/** 存档文件夹名的路径安全检查，同 worldArg；参数是一组存档时逐个过。 */
export function checkMockWorldName(world: string): void {
  if (!isSafeId(world)) throw invalid("world", "unsafe", `存档文件夹名不合法：${JSON.stringify(world)}`);
}

function requireWorld(instance: MockInstance, world: string): WorldDto {
  const found = instance.content.worlds.find((w) => w.dir_name === world);
  if (found === undefined) throw new IpcError("world_not_found", `未找到实例 ${instance.dto.id} 中的存档 ${world}`, { version_id: instance.dto.id, world });
  return found;
}

/** 这个实例的备份记在哪一层：共用存档的几个实例看到同一份。 */
function backupScope(id: string): string {
  return isolatedOf(requireInstance(id)) ? id : SHARED_BACKUPS;
}

function scopedBackups(scope: string, world: string): WorldBackupDto[] {
  const book = backups[scope];
  if (book === undefined) return [];
  const list = book[world];
  return list === undefined ? [] : list;
}

function setScopedBackups(scope: string, world: string, list: WorldBackupDto[]): void {
  const book = backups[scope] === undefined ? {} : backups[scope];
  if (list.length === 0) delete book[world];
  else book[world] = list;
  if (Object.keys(book).length === 0) delete backups[scope];
  else backups[scope] = book;
}

function worldBackups(id: string, world: string): WorldBackupDto[] {
  return scopedBackups(backupScope(id), world);
}

function setWorldBackups(id: string, world: string, list: WorldBackupDto[]): void {
  setScopedBackups(backupScope(id), world, list);
}

/** 与后端 merge_scope_dir 一致：把旧名字下的备份并进新名字下，新名字下原有的留着。 */
function mergeScope(from: string, to: string): void {
  const book = backups[from];
  if (book === undefined) return;
  for (const [world, list] of Object.entries(book)) setScopedBackups(to, world, [...scopedBackups(to, world), ...list]);
  delete backups[from];
}

function backupNotFound(id: string, world: string, file: string): IpcError {
  return new IpcError("world_backup_not_found", `未找到实例 ${id} 中存档 ${world} 的备份 ${file}`, { id, world, file });
}

/** 毫秒撞名时加 1 毫秒，与后端一致。 */
function freshBackupTime(id: string, world: string): number {
  const taken = new Set(worldBackups(id, world).map((b) => b.created_at));
  let at = Date.now();
  while (taken.has(at)) at += 1;
  return at;
}

/**
 * 与后端 plan_prune 一致：先按每个存档保留最近 keep_per_world 份自动备份，再在全部备份超过总量上限时从全局最旧的
 * 自动备份删起；手动备份从不删，刚写成的那一份（keep）不参与第二步。返回删掉的份数。
 */
function pruneBackups(keep: { scope: string; world: string; file: string }): number {
  const policy = mockWorldBackupSettings();
  const limit = policy.max_total_gb * GIB;
  let pruned = 0;
  for (const [scope, book] of Object.entries(backups)) {
    for (const [world, list] of Object.entries(book)) {
      const autos = list.filter((b) => b.kind === "auto").sort((a, b) => b.created_at - a.created_at);
      const doomed = new Set(autos.slice(policy.keep_per_world).map((b) => b.file));
      if (doomed.size === 0) continue;
      pruned += doomed.size;
      setScopedBackups(
        scope,
        world,
        list.filter((b) => !doomed.has(b.file)),
      );
    }
  }
  const all = Object.entries(backups).flatMap(([scope, book]) => Object.entries(book).flatMap(([world, list]) => list.map((entry) => ({ scope, world, entry }))));
  let total = all.reduce((sum, b) => sum + b.entry.size_bytes, 0);
  const candidates = all
    .filter((b) => b.entry.kind === "auto" && !(b.scope === keep.scope && b.world === keep.world && b.entry.file === keep.file))
    .sort((a, b) => a.entry.created_at - b.entry.created_at);
  for (const c of candidates) {
    if (total <= limit) break;
    setScopedBackups(
      c.scope,
      c.world,
      scopedBackups(c.scope, c.world).filter((b) => b.file !== c.entry.file),
    );
    total -= c.entry.size_bytes;
    pruned += 1;
  }
  return pruned;
}

function backupDir(instance: MockInstance, world: string): { scope: WorldBackupListDto["scope"]; dir: string } {
  // 与后端一样按隔离生效值分作用域：不隔离的实例共用 .minecraft/saves，备份也放在共用的那一层
  return isolatedOf(instance) ? { scope: "instance", dir: scopeDir(instance.dto.id, world) } : { scope: "shared", dir: scopeDir(SHARED_BACKUPS, world) };
}

/** 实例上占着 wanted 里哪一件事；都没有为 null。 */
function heldActivity(instance: MockInstance, wanted: readonly InstanceActivity[]): InstanceActivity | null {
  const held = holds.get(instance.dto.id.toLowerCase());
  const hit = held === undefined ? undefined : held.find((h) => wanted.includes(h.activity));
  return hit === undefined ? null : hit.activity;
}

const GAME_ACTIVITIES: readonly InstanceActivity[] = ["launching", "running"];

/**
 * 与后端 ensure_shared_world_free 一致：实例锁只管自己，共用存档要另查别的实例的游戏。逐个看在启动或运行的各个实例，
 * 不能看到第一局就停：先遇到的那一局隔离时，后面还可能有共用存档的。任一与它同为不隔离的实例正开着游戏，就可能正打开着
 * 这份共用存档，报 instance_busy，detail 为遇到的第一个这样的实例与它的启动或运行。
 */
function ensureSharedWorldFree(id: string): void {
  const key = id.toLowerCase();
  for (const other of instances) {
    if (other.dto.id.toLowerCase() === key) continue;
    const game = heldActivity(other, GAME_ACTIVITIES);
    if (game === null) continue;
    if (!isolatedOf(requireInstance(id)) && !isolatedOf(other)) throw busyError(other.dto.id, game);
  }
}

/**
 * 与后端 ensure_game_closed 一致：换资源包、光影、数据包的旧文件之前，本实例或共用同一个工作目录的另一个不隔离实例在启动、
 * 运行时报 instance_busy。
 */
export function ensureMockGameClosed(id: string): void {
  const game = heldActivity(requireInstance(id), GAME_ACTIVITIES);
  if (game !== null) throw busyError(id, game);
  ensureSharedWorldFree(id);
}

/**
 * 与后端 ensure_shared_worlds_settled 一致，方向与上面相反：另一个也不隔离的实例正在备份、恢复或导出共用存档，或在
 * 升级前把共用存档复制进自己的目录时，这个实例的游戏一起来就可能打开同一份存档，启动报 instance_busy，detail 为那个
 * 实例与它占着的 backing_up 或 upgrading。启动 mock 占住实例之后、登记任务之前调用。
 */
export function ensureMockSharedWorldsSettled(id: string): void {
  const key = id.toLowerCase();
  const others = instances.filter((other) => other.dto.id.toLowerCase() !== key && heldActivity(other, ["backing_up", "upgrading"]) !== null);
  // 没有别的实例在备份时不看自己的存档作用域：每次启动都会经过这里
  if (others.length === 0) return;
  if (isolatedOf(requireInstance(id))) return;
  const shared = others.find((other) => !isolatedOf(other));
  if (shared === undefined) return;
  const activity = heldActivity(shared, ["backing_up", "upgrading"]);
  if (activity === null) throw new Error(`mock 实例 ${shared.dto.id} 刚筛出来却没占着备份或升级`);
  throw busyError(shared.dto.id, activity);
}

/** 存档正被导出整合包整份读走的实例（原样 id，同一实例可有多份），与后端互斥表里那份记录同一口径。 */
const savesReaders: string[] = [];
/** 正往存档里装数据包的实例，同上。 */
const savesWriters: string[] = [];

function markSaves(marked: string[], id: string): () => void {
  marked.push(id);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    marked.splice(marked.indexOf(id), 1);
  };
}

/** 记下实例的存档正被整份读走（导出整合包勾了存档），返回撤销函数；与后端一样先记下、再查备份与恢复。 */
export function markMockSavesRead(id: string): () => void {
  return markSaves(savesReaders, id);
}

/** 记下实例正往存档里写（装数据包），返回撤销函数；与后端一样先记下、再查备份、恢复与读存档的导出。 */
export function markMockSavesWritten(id: string): () => void {
  return markSaves(savesWriters, id);
}

/** 与后端 saves_holder 一致：marked 里和实例 id 用同一份存档的那个实例，它自己或同为不隔离的实例。 */
function savesHolder(id: string, marked: readonly string[]): string | undefined {
  // 没有记录时不看自己的存档作用域：每次恢复、备份都会经过这里
  if (marked.length === 0) return undefined;
  const key = id.toLowerCase();
  const own = marked.find((other) => other.toLowerCase() === key);
  if (own !== undefined) return own;
  if (isolatedOf(requireInstance(id))) return undefined;
  return marked.find((other) => !isolatedOf(requireInstance(other)));
}

/** 导出整合包与装数据包对外都是「改动中」，所以 activity 报 modifying，正文写明在做什么。 */
function savesBusy(id: string, message: string): IpcError {
  return new IpcError("instance_busy", message, { id, activity: "modifying" });
}

/** 与后端同序：恢复要替换存档，本实例或共用这份存档的另一个不隔离实例正在导出带存档的整合包时报 instance_busy。 */
function ensureSavesNotRead(id: string): void {
  const reader = savesHolder(id, savesReaders);
  if (reader !== undefined) throw savesBusy(reader, `实例 ${reader} 正在导出带存档的整合包，请稍后重试`);
}

/** 备份、恢复、导出存档与带存档的导出整合包：本实例或共用这份存档的实例正在装数据包时报 instance_busy。 */
function ensureSavesNotWritten(id: string): void {
  const writer = savesHolder(id, savesWriters);
  if (writer !== undefined) throw savesBusy(writer, `实例 ${writer} 正在向存档安装数据包，请稍后重试`);
}

/** 与后端 ensure_saves_settled_for_reading 一致：导出整合包要把存档整份读走，存档会变的时候报 instance_busy。 */
export function ensureMockSavesSettledForReading(id: string): void {
  const own = heldActivity(requireInstance(id), ["launching", "running", "backing_up"]);
  if (own !== null) throw busyError(id, own);
  ensureSharedWorldFree(id);
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotWritten(id);
}

/** 与后端 ensure_saves_free_for_writing 一致：备份、恢复或读存档的导出进行中不能往存档里写。 */
export function ensureMockSavesFreeForWriting(id: string): void {
  if (heldActivity(requireInstance(id), ["backing_up"]) !== null) throw busyError(id, "backing_up");
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotRead(id);
}

/** 与后端 ensure_saves_free_for_launch 一致：别的不隔离实例在备份，或存档正被打进整合包时不能启动。 */
export function ensureMockSavesFreeForLaunch(id: string): void {
  ensureMockSharedWorldsSettled(id);
  ensureSavesNotRead(id);
}

/**
 * 备份、恢复、导出共用的长任务外壳：先占住实例（启动、运行中报 instance_busy），共用存档再查别的实例的游戏，
 * 恢复再查有没有导出在读存档，最后登记任务，结束（含失败）放开。打包与解压按文件数推进度，期间被取消即以 cancelled 拒绝。
 */
async function worldTask<T>(taskId: string, id: string, replacesSaves: boolean, work: () => Promise<T>): Promise<T> {
  const release = occupyMockSaves(id, replacesSaves);
  try {
    beginMockTask(taskId);
  } catch (error) {
    release();
    throw error;
  }
  try {
    return await work();
  } finally {
    endMockTask(taskId);
    release();
  }
}

/** 以「备份」占住实例去动它的存档，与后端 occupy_saves 同序；返回放开的函数。被拒时什么都不占。 */
export function occupyMockSaves(id: string, replacesSaves: boolean): () => void {
  const release = acquire(id, "backing_up");
  try {
    ensureSharedWorldFree(id);
    if (replacesSaves) ensureSavesNotRead(id);
    ensureSavesNotWritten(id);
  } catch (error) {
    release();
    throw error;
  }
  return release;
}

/** 与后端 ensure_shared_saves_readable 一致：已占住的实例要从共用存档里复制时，同 occupyMockSaves 只读的那几条。 */
export function ensureMockSharedSavesReadable(id: string): void {
  ensureSharedWorldFree(id);
  ensureSavesNotWritten(id);
}

/** 改实例的隔离设置，返回原来的值；升级前转成隔离与退回时用。 */
export function setMockIsolation(id: string, isolation: InstanceSettingsDto["isolation"]): InstanceSettingsDto["isolation"] {
  const instance = requireInstance(id);
  const previous = instance.settings.isolation;
  instance.settings = { ...instance.settings, isolation };
  return previous;
}

/** 导入、复制存档的长任务外壳，同备份（见 worldTask）。 */
export const mockWorldTask = worldTask;

/** 实例的存档列表；改动经 setMockWorlds 写回。 */
export function mockWorldsOf(id: string): readonly WorldDto[] {
  return requireInstance(id).content.worlds;
}

export function setMockWorlds(id: string, worlds: WorldDto[]): void {
  requireInstance(id).content.worlds = worlds;
}

/** 实例里的存档；不在报 world_not_found，与后端同形。 */
export function requireMockWorld(id: string, world: string): WorldDto {
  return requireWorld(requireInstance(id), world);
}

/** 打包、解压与复制的假进度，按体积推。 */
export const mockFakePack = fakePack;

/** 下一次改名时存档备份挪不动的原因；null 为照常。 */
let pendingBackupsMoveFailure: string | null = null;

/** 下一次改名时备份目录挪不动（模拟被别的程序占着）：改名照常落盘，备份留在旧名下，命令报 world_backups_not_moved。 */
export function failNextMockBackupsMove(cause = "拒绝访问。 (os error 5)"): void {
  pendingBackupsMoveFailure = cause;
}

/** 存档打成 zip 后的大小：mock 按存档体积的九成算。 */
function packedSize(world: WorldDto): number {
  return Math.round(world.size_bytes * 0.9);
}

/** 打包或解压的假进度：24 个文件，按 MOCK_STEP_MS 推进。 */
function fakePack(taskId: string, bytes: number): Promise<void> {
  return fakeDownload(taskId, 24, Math.max(1, Math.round(bytes / 24)));
}

async function backupWorld(args: MockArgs): Promise<BackupResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  ensureMockGameDir(args, "backup_world");
  return worldTask(taskId, id, false, async () => {
    const instance = requireInstance(id);
    const found = requireWorld(instance, world);
    ensureBackupIndexReadable(backupScope(id), world);
    stage(taskId, `正在打包「${world}」`);
    await fakePack(taskId, packedSize(found));
    return recordManualBackup(instance, found);
  });
}

/** 写进一份手动备份并按保留策略清理，与后端 backup_world 以手动方式写成之后的那一段一致。 */
function recordManualBackup(instance: MockInstance, found: WorldDto): BackupResultDto {
  const id = instance.dto.id;
  const entry = backupEntry(freshBackupTime(id, found.dir_name), "manual", packedSize(found), found.name);
  setWorldBackups(id, found.dir_name, [...worldBackups(id, found.dir_name), entry]);
  // 与后端一致：自动备份关着时不清理，手动备份不借机删以前的自动备份
  const pruned = mockWorldBackupSettings().auto ? pruneBackups({ scope: backupScope(id), world: found.dir_name, file: entry.file }) : 0;
  return { backup: entry, pruned };
}

/**
 * 升级前的存档备份：不占实例（升级已占着），只把一份手动备份记进备份表并按保留策略清理，打包的假进度由调用方推。
 * 存档不在报 world_not_found，与后端同一处。
 */
export function recordMockManualBackup(id: string, world: string): WorldBackupDto {
  const instance = requireInstance(id);
  return recordManualBackup(instance, requireWorld(instance, world)).backup;
}

/**
 * 与后端 auto_backup_after_session 一致：这一局进过的存档各写一份自动备份，写完按保留策略清理，返回备份成了的存档。
 * 存档这时已经不在的不算。启动 mock 在游戏退出后调用，占用由它持有到这里返回。
 */
export function autoBackupMockWorlds(id: string, worlds: readonly string[]): string[] {
  if (worlds.length === 0) return [];
  const instance = requireInstance(id);
  return worlds.filter((world) => {
    const found = instance.content.worlds.find((w) => w.dir_name === world);
    if (found === undefined) return false;
    const entry = backupEntry(freshBackupTime(id, world), "auto", packedSize(found), found.name);
    setWorldBackups(id, world, [...worldBackups(id, world), entry]);
    pruneBackups({ scope: backupScope(id), world, file: entry.file });
    return true;
  });
}

/** 与后端同一份步骤表：每次恢复都按这三步报全，现在的存档不在时换上那一步也照报。 */
const RESTORE_PLAN: readonly InstallPhase[] = ["restore_verify", "restore_extract", "restore_commit"];

/** 存档的来源：缺省为 null（替换本实例的存档），给了就要是列表交出的那两种形状之一。 */
function sourceArg(args: MockArgs): WorldSourceDto | null {
  const raw = args.source;
  if (raw === undefined || raw === null) return null;
  const source = raw as Record<string, unknown>;
  if (source.scope === "shared") return { scope: "shared" };
  if (source.scope === "instance" && typeof source.id === "string") {
    if (!isSafeId(source.id)) throw invalid("id", "unsafe_id", `实例 id 不合法：${JSON.stringify(source.id)}`, { id: source.id });
    return { scope: "instance", id: source.id };
  }
  throw invalid("source", "unknown", `无法识别的存档来源：${JSON.stringify(raw)}`);
}

/**
 * 换掉清单无法解析的备份目录，每项是来源名下的一个存档；给空表即一个都没有。与后端一致：找回时这些存档不列出，备份目录记进
 * unreadable；直接读写这个存档的备份清单时报 json_file_invalid。
 */
export function setMockUnreadableBackupIndexes(entries: readonly { source: WorldSourceDto; world: string }[]): void {
  unreadableIndexes = entries.map(({ source, world }) => ({ scope: source.scope === "shared" ? SHARED_BACKUPS : source.id, world }));
}

function backupIndexUnreadable(scope: string, world: string): boolean {
  return unreadableIndexes.some((u) => u.scope === scope && u.world === world);
}

function ensureBackupIndexReadable(scope: string, world: string): void {
  if (backupIndexUnreadable(scope, world)) throw backupIndexInvalid(scopeDir(scope, world));
}

/** 与后端 read_backup_index 读到解析不了的清单时同形：码 json_file_invalid，detail.path 是备份目录下的清单文件。 */
function backupIndexInvalid(dir: string): IpcError {
  const path = `${dir}\\index.json`;
  return new IpcError("json_file_invalid", `无法解析存档备份清单 ${path}：expected value at line 1 column 1`, { path });
}

/**
 * 与后端 recoverable_worlds 一致：本实例那份存档里文件夹已不在的在前，别的实例（含已删除的）与共用存档的在后，两组各按最近一份备份从新到旧。
 * 清单无法解析的存档不列出，各实例看到的都是同一份 unreadable。
 */
function recoverableWorlds(id: string): RecoverableWorldsDto {
  const instance = requireInstance(id);
  const own = backupScope(id).toLowerCase();
  const worlds: RecoverableWorldDto[] = [];
  for (const [scope, book] of Object.entries(backups)) {
    for (const [world, list] of Object.entries(book)) {
      if (backupIndexUnreadable(scope, world)) continue;
      const missing = scope.toLowerCase() === own;
      if (list.length === 0 || (missing && instance.content.worlds.some((w) => w.dir_name === world))) continue;
      const sorted = [...list].sort((a, b) => b.created_at - a.created_at);
      const shared = scope === SHARED_BACKUPS;
      worlds.push({
        world,
        source: shared ? { scope: "shared" } : { scope: "instance", id: scope },
        missing,
        instance_deleted: !shared && !instances.some((i) => i.dto.id.toLowerCase() === scope.toLowerCase()),
        backups: sorted,
        total_bytes: sorted.reduce((sum, b) => sum + b.size_bytes, 0),
      });
    }
  }
  worlds.sort((a, b) => Number(b.missing) - Number(a.missing) || b.backups[0].created_at - a.backups[0].created_at);
  return { worlds, unreadable: unreadableIndexes.map((u) => scopeDir(u.scope, u.world)) };
}

/**
 * 与后端 recover_world 一致：把来源名下的一份备份恢复成实例 id 的新存档，从不替换已有的存档，撞上同名的按游戏的写法另起
 * 「world (1)」。来源是别的实例时以改动占住它（挡开改名、删除、移动，不挡它的游戏）。
 */
function recoverWorld(taskId: string, id: string, source: WorldSourceDto, world: string, file: string): Promise<RestoreResultDto> {
  const scope = source.scope === "shared" ? SHARED_BACKUPS : source.id;
  return worldTask(taskId, id, true, async () => {
    const release = source.scope === "instance" && source.id.toLowerCase() !== id.toLowerCase() ? acquire(source.id, "modifying") : null;
    try {
      const instance = requireInstance(id);
      ensureBackupIndexReadable(scope, world);
      const entry = scopedBackups(scope, world).find((b) => b.file === file);
      if (entry === undefined) throw backupNotFound(source.scope === "shared" ? id : source.id, world, file);
      phase(taskId, RESTORE_PLAN, "restore_verify");
      stage(taskId, "正在校验备份");
      phase(taskId, RESTORE_PLAN, "restore_extract");
      stage(taskId, "正在解压备份");
      await fakePack(taskId, entry.size_bytes);
      phase(taskId, RESTORE_PLAN, "restore_commit");
      const taken = (name: string) => instance.content.worlds.some((w) => w.dir_name.toLowerCase() === name.toLowerCase());
      let placed = world;
      for (let n = 1; taken(placed); n += 1) placed = `${world} (${n})`;
      const restored: WorldDto = {
        dir_name: placed,
        level_status: "ok",
        level_error: null,
        name: entry.level_name,
        mode: null,
        last_played: entry.created_at,
        game_version: null,
        size_bytes: Math.round(entry.size_bytes / 0.9),
        modified_at: Date.now(),
      };
      instance.content.worlds = [...instance.content.worlds, restored];
      return { world: placed, previous_in_recycle_bin: false };
    } finally {
      release?.();
    }
  });
}

async function restoreWorldBackup(args: MockArgs): Promise<RestoreResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  const file = str(args, "file");
  const source = sourceArg(args);
  ensureMockGameDir(args, "restore_world_backup");
  if (source !== null) return recoverWorld(taskId, id, source, world, file);
  return worldTask(taskId, id, true, async () => {
    const instance = requireInstance(id);
    ensureBackupIndexReadable(backupScope(id), world);
    const entry = worldBackups(id, world).find((b) => b.file === file);
    if (entry === undefined) throw backupNotFound(id, world, file);
    phase(taskId, RESTORE_PLAN, "restore_verify");
    stage(taskId, "正在校验备份");
    phase(taskId, RESTORE_PLAN, "restore_extract");
    stage(taskId, "正在解压备份");
    await fakePack(taskId, entry.size_bytes);
    const existing = instance.content.worlds.find((w) => w.dir_name === world);
    phase(taskId, RESTORE_PLAN, "restore_commit");
    if (existing !== undefined) stage(taskId, "正在将当前存档移至回收站");
    const restored: WorldDto = {
      dir_name: world,
      level_status: "ok",
      level_error: null,
      name: entry.level_name,
      mode: existing === undefined ? null : existing.mode,
      last_played: entry.created_at,
      game_version: null,
      size_bytes: Math.round(entry.size_bytes / 0.9),
      modified_at: Date.now(),
    };
    instance.content.worlds = [...instance.content.worlds.filter((w) => w.dir_name !== world), restored];
    return { world, previous_in_recycle_bin: existing !== undefined };
  });
}

async function exportWorld(args: MockArgs): Promise<ExportResultDto> {
  const taskId = str(args, "taskId");
  const id = str(args, "id");
  const world = worldArg(args);
  const dest = str(args, "dest");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(dest)) throw invalid("dest", "not_absolute", `导出位置须是绝对路径：${dest}`);
  if (!dest.toLowerCase().endsWith(".zip")) throw invalid("dest", "not_zip", `导出文件须是 .zip：${dest}`);
  ensureMockGameDir(args, "export_world");
  const result = await worldTask(taskId, id, false, async () => {
    const instance = requireInstance(id);
    const found = requireWorld(instance, world);
    stage(taskId, `正在打包「${world}」`);
    await fakePack(taskId, packedSize(found));
    return { path: dest, size_bytes: packedSize(found) };
  });
  recordMockExport(result.path);
  return result;
}

/**
 * 在资源管理器里选中过的路径，按调用先后。浏览器里没有资源管理器，测试据此断言「打开所在文件夹」选中的是哪个文件。
 * 导出的是同一个数组，reset 只清空不换引用，测试模块里早先拿到的引用一直有效。
 */
export const mockRevealedPaths: string[] = [];

/** 这次运行里导出存档、整合包与诊断包写成的文件；与后端一样，「打开所在文件夹」只放行这些与备份区里的路径。 */
const exportedFiles = new Set<string>();

export function recordMockExport(path: string): void {
  exportedFiles.add(path);
}

/** 浏览器里没有真实路径：拆开分隔符、折叠 . 与 ..，再看是否落在备份根之下，与后端按真实路径比的结论一致。 */
function insideMockBackups(path: string): boolean {
  const parts: string[] = [];
  for (const part of path.split(/[\\/]+/)) {
    if (part === "" || part === ".") continue;
    if (part === "..") parts.pop();
    else parts.push(part.toLowerCase());
  }
  return mockBackupsRoot()
    .toLowerCase()
    .split(/[\\/]+/)
    .filter((part) => part !== "")
    .every((part, index) => parts[index] === part);
}

function revealInFolder(args: MockArgs): void {
  const path = str(args, "path");
  if (!/^([A-Za-z]:[\\/]|\\\\)/.test(path)) throw invalid("path", "relative", `要定位的路径必须是绝对路径：${path}`);
  if (!exportedFiles.has(path) && !insideMockBackups(path)) throw invalid("path", "not_launcher_output", `只能定位启动器生成的文件：${path}`);
  mockRevealedPaths.push(path);
}

// ---------------------------------------------------------------- 移到其他游戏目录（与后端 instance_move 同一套规则）

/** 目标盘除了要写的字节，至少还要留出这么多，与后端一致。 */
const MOVE_MARGIN_BYTES = 256 * MB;
/** 假磁盘各盘的剩余空间；E 盘故意很满，选到它上面的文件夹能看到空间不够。没列出的卷按很空算。 */
const MOCK_FREE_BYTES: Readonly<Record<string, number>> = { "c:": 38 * GIB, "d:": 120 * GIB, "e:": 1536 * MB };
const MOCK_FREE_BYTES_ELSEWHERE = 500 * GIB;
/** 一个版本要的共用文件（库、资源、日志配置）的粗略量；目标里已有游戏文件时大多已在，只缺这个版本独有的那些。 */
const MOCK_DEPENDENCIES_FULL = { files: 3460, bytes: 712 * MB };
const MOCK_DEPENDENCIES_PARTIAL = { files: 186, bytes: 94 * MB };
/** 带过去的基底版本只有版本 JSON 与客户端 jar。 */
const MOCK_BASE_FILES = 2;
const MOCK_BASE_BYTES = 26 * MB;
/** 与后端同一份步骤表：跨卷先复制、读回校验再提交，同卷直接改名过去。 */
const MOVE_CROSS_VOLUME_PLAN: readonly InstallPhase[] = ["move_dependencies", "move_copy", "move_verify", "move_commit"];
const MOVE_SAME_VOLUME_PLAN: readonly InstallPhase[] = ["move_dependencies", "move_commit"];

/** 卷：盘符，或 UNC 路径的 \\主机\共享。 */
function volumeOf(path: string): string {
  const unc = /^[\\/]{2}([^\\/]+)[\\/]([^\\/]+)/.exec(path);
  return (unc === null ? path.slice(0, 2) : `\\\\${unc[1]}\\${unc[2]}`).toLowerCase();
}

function freeBytesOf(path: string): number {
  const listed = MOCK_FREE_BYTES[volumeOf(path)];
  return listed === undefined ? MOCK_FREE_BYTES_ELSEWHERE : listed;
}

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
    instances = instances.filter((i) => i.dto.id !== id);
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
      pins = pins.filter((pin) => pin !== id);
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

export const handlers: MockHandlers = {
  get_name_charset: () => nameCharset,
  // 与后端一样按小写 id 的码位顺序排，不按语言区域排序。
  list_instances: () =>
    instances.map(toDto).sort((a, b) => {
      const [x, y] = [a.id.toLowerCase(), b.id.toLowerCase()];
      return x < y ? -1 : x > y ? 1 : 0;
    }),

  get_instance_settings: (args) => requireInstance(str(args, "id")).settings,

  // 与后端同序：格式不对先报，再占住实例（改名、删除、新建、补全进行中报 instance_busy），之后才校验取值与实例是否存在。
  set_instance_settings: (args) => {
    const id = str(args, "id");
    const settings = parseSettings(args.settings);
    return withMockInstance(id, "modifying", () => {
      validateSettings(settings);
      const instance = requireInstance(id);
      commitSettings(instance, settings);
      return settings;
    });
  },

  import_cover_image: importCoverImage,

  get_launch_hooks: (args) => requireInstance(str(args, "id")).hooks ?? defaultHooks(),

  // 与后端同序：格式不对先报，再占住实例，之后才校验取值与实例是否存在。
  set_launch_hooks: (args) => {
    const id = str(args, "id");
    const hooks = parseHooks(args.hooks);
    return withMockInstance(id, "modifying", () => {
      validateHooks(hooks);
      requireInstance(id).hooks = hooks;
      return hooks;
    });
  },

  list_instance_content: (args) => {
    const id = str(args, "id");
    const instance = requireInstance(id);
    if (instance.dto.status === "broken") throw versionJsonUnusable(instance);
    return instance.content;
  },

  get_sidebar_pins: () => pins.filter((pin) => find(pin) !== undefined),

  set_sidebar_pins: (args) => {
    const next = args.pins;
    if (!Array.isArray(next) || next.some((p) => typeof p !== "string")) throw new Error("mock：pins 应为字符串数组");
    const list = next as string[];
    const pinsError = (reason: string, message: string, id: string | null) =>
      new IpcError("invalid_argument", `侧栏固定列表不合法：${message}`, { field: "pins", reason, id });
    if (list.length > SIDEBAR_PIN_MAX) throw pinsError("too_many", "侧栏最多固定 5 个实例", null);
    const dup = list.find((pin, i) => list.indexOf(pin) !== i);
    if (dup !== undefined) throw pinsError("duplicate", "同一个实例重复固定", dup);
    const missing = list.find((pin) => find(pin) === undefined);
    if (missing !== undefined) throw pinsError("not_found", "要固定的实例不存在", missing);
    pins = [...list];
    return pins;
  },

  install_version: installVersion,

  repair_instance: repairInstance,

  template_info: () => templateInfo(),

  // 与后端同序：先认实例，再占住（改名、删除、安装、补全进行中报 instance_busy；与运行中的游戏兼容），之后才读工作目录
  save_instance_as_template: (args) => {
    const id = str(args, "id");
    requireInstance(id);
    return withMockInstance(id, "modifying", () => {
      // mock 没有真实的工作目录：没进过游戏的实例按「还没写出 options.txt 与服务器列表」处理
      if (mockPlaySummary(id) === null) {
        throw new IpcError(TEMPLATE_SOURCE_EMPTY_ERROR_CODE, `实例 ${id} 的游戏目录中尚无 options.txt 或服务器列表。请启动一次游戏后再保存`, { id, files: TEMPLATE_FILES });
      }
      template = {
        files: [
          { name: "options.txt", size: 2048 },
          { name: "servers.dat", size: 512 },
        ],
        source_instance: id,
        saved_at: Date.now(),
      };
      return templateInfo();
    });
  },

  clear_template: () => {
    template = null;
    return templateInfo();
  },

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
        instances = instances.filter((i) => i.dto.id !== id);
        forgetMockMods(id);
      }
      // 目录已不在时也清：残留的记录会被之后新建的同名实例继承
      forgetMockLaunchRecords(id);
      forgetMockModpackSync(id);
      forgetMockUpgradeRecord(id);
      pins = pins.filter((pin) => pin !== id);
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
      pins = pins.map((pin) => (pin === id ? newName : pin));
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

  list_manifest: () => manifestDto(),

  list_optifine_builds: (args): OptiFineBuildDto[] => mockOptiFineBuilds(str(args, "mcVersion"), optStr(args, "forgeVersion")),

  list_loader_versions: (args) => {
    const loader = loaderChoice(str(args, "loader"));
    const mcVersion = str(args, "mcVersion");
    // 表里没有即该加载器不支持这个版本：与后端一样返回空列表。
    return LOADER_VERSIONS[`${loader}:${mcVersion}`] ?? [];
  },

  required_java: (args) => {
    const mcVersion = str(args, "mcVersion");
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    return entry.java;
  },

  version_requirements: (args): VersionRequirementsDto => {
    const mcVersion = str(args, "mcVersion");
    const entry = MANIFEST.find((v) => v.id === mcVersion);
    if (!entry) throw new IpcError("install_failed", `installer jar 内缺少条目: 版本清单中的 ${mcVersion}`);
    return { java_major: entry.java, download_bytes: entry.downloadBytes };
  },

  backup_world: backupWorld,

  list_world_backups: (args): WorldBackupListDto => {
    const id = str(args, "id");
    const world = worldArg(args);
    const instance = requireInstance(id);
    const dir = backupDir(instance, world);
    ensureBackupIndexReadable(backupScope(id), world);
    // 存档文件夹已经不在时照常列出它留下的备份，与后端一致
    const list = [...worldBackups(id, world)].sort((a, b) => b.created_at - a.created_at);
    return { world, ...dir, backups: list, total_bytes: list.reduce((sum, b) => sum + b.size_bytes, 0) };
  },

  list_recoverable_worlds: (args) => recoverableWorlds(str(args, "id")),

  restore_world_backup: restoreWorldBackup,

  // 删一份备份只动备份目录，游戏运行中照常可以删
  delete_world_backup: (args) => {
    const id = str(args, "id");
    const world = worldArg(args);
    const file = str(args, "file");
    // 与后端同序：先校验入参，再占住实例（改名、删除、新建、补全进行中报 instance_busy；与运行中的游戏、备份兼容）
    return withMockInstance(id, "modifying", () => {
      ensureBackupIndexReadable(backupScope(id), world);
      const list = worldBackups(id, world);
      if (!list.some((b) => b.file === file)) throw backupNotFound(id, world, file);
      setWorldBackups(
        id,
        world,
        list.filter((b) => b.file !== file),
      );
    });
  },

  export_world: exportWorld,

  preview_instance_move: (args) => previewMove(str(args, "id"), str(args, "target")),

  move_instance: moveInstance,

  reveal_in_folder: (args) => revealInFolder(args),
  open_folder: (args) => {
    const target = str(args, "target");
    const id = optStr(args, "id");
    const world = optStr(args, "world");
    if (!(FOLDER_TARGETS as readonly string[]).includes(target)) throw invalid("target", "unknown", `无法识别的文件夹类型 ${target}`);
    if (target === "game_dir" || target === "data_dir" || target === "launcher_logs") return;
    if (id === null) throw invalid("id", "missing", `打开 ${target} 需要实例 id`);
    if (target === "world" || target === "world_datapacks") {
      if (world === null) throw invalid("world", "missing", "打开存档需要存档文件夹名");
      if (!isSafeId(world)) throw invalid("world", "unsafe", `存档文件夹名不合法：${JSON.stringify(world)}`);
    }
    const resolve = () => {
      const instance = requireInstance(id);
      // 工作目录要从版本 JSON 推出来，版本 JSON 坏了的实例只能打开实例目录本身。
      if (target !== "instance" && instance.dto.status === "broken") throw versionJsonUnusable(instance);
      if ((target === "world" || target === "world_datapacks") && !instance.content.worlds.some((w) => w.dir_name === world)) {
        throw invalid("world", "world_missing", `存档 ${world} 不存在`, { world });
      }
    };
    // 工作目录下的子目录不存在时后端会先建出来，建目录期间占住实例，免得改名、删除进行中按旧路径建出空目录。
    // 浏览器里没有文件管理器可开，校验通过即视为已打开。
    if (target === "instance" || target === "world") resolve();
    else withMockInstance(id, "modifying", resolve);
  },
};

export function reset(): void {
  instances = seedInstances();
  pins = ["樱花生存", "1.21.1"];
  template = null;
  backups = seedBackups();
  unreadableIndexes = seedUnreadableIndexes();
  holds.clear();
  pendingBackupsMoveFailure = null;
  pendingMoveConfigFailure = null;
  pendingMoveBaseRecordFailure = null;
  gameDirDataProblems = [];
  savesReaders.length = 0;
  savesWriters.length = 0;
  mockRevealedPaths.length = 0;
  exportedFiles.clear();
  nameCharset = null;
}

interface InstancesSnapshot {
  instances: MockInstance[];
  pins: string[];
  template: MockTemplate | null;
  backups: BackupBook;
}

// 实例此刻在做的事只在进程内有意义：刷新等于启动器重启，不存。默认设置在后端存于数据目录，跟着实例一起存。
// 版本 4：实例多了直达能力，另存存档备份表与默认设置。版本 5：实例多了卡面图片目录里的文件。
// 版本 6：实例多了目录里名字对不上的版本 JSON。版本 7：损坏原因由一句话改成种类加参数。
// 版本 8：实例多了版本目录的 mods、saves 里有没有内容。
export const persist: MockPersist = {
  version: 8,
  snapshot: (): InstancesSnapshot => ({ instances, pins, template, backups }),
  restore: (data) => {
    const saved = data as InstancesSnapshot;
    instances = saved.instances;
    pins = saved.pins;
    template = saved.template;
    backups = saved.backups;
  },
};
