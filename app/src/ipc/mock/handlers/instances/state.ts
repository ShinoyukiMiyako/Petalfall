import type {
  BackupKind,
  InstanceContentDto,
  InstanceDto,
  InstanceModpackDto,
  InstanceSettingsDto,
  LaunchHooksDto,
  TemplateFileDto,
  WorldBackupDto,
  WorldSourceDto,
} from "../../../instances";
import type { MockPersist } from "../../types";

export const DAY = 86_400_000;
export const MB = 1_048_576;
export const GIB = 1024 * MB;

/** 目标盘除了要写的字节，至少还要留出这么多，与后端一致。 */
export const MOVE_MARGIN_BYTES = 256 * MB;
/** 假磁盘各盘的剩余空间；E 盘故意很满，选到它上面的文件夹能看到空间不够。没列出的卷按很空算。 */
const MOCK_FREE_BYTES: Readonly<Record<string, number>> = { "c:": 38 * GIB, "d:": 120 * GIB, "e:": 1536 * MB };
const MOCK_FREE_BYTES_ELSEWHERE = 500 * GIB;

/** 卷：盘符，或 UNC 路径的 \\主机\共享。 */
export function volumeOf(path: string): string {
  const unc = /^[\\/]{2}([^\\/]+)[\\/]([^\\/]+)/.exec(path);
  return (unc === null ? path.slice(0, 2) : `\\\\${unc[1]}\\${unc[2]}`).toLowerCase();
}

export function freeBytesOf(path: string): number {
  const listed = MOCK_FREE_BYTES[volumeOf(path)];
  return listed === undefined ? MOCK_FREE_BYTES_ELSEWHERE : listed;
}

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

export interface MockInstance {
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

export function defaultSettings(): InstanceSettingsDto {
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
    window_follows_global: null,
  };
}

export function emptyContent(): InstanceContentDto {
  return { resource_packs: [], shader_packs: [], worlds: [] };
}

/**
 * 版本能否直达，与后端一样只看启动参数规则；mock 没有版本 JSON，按版本号推出真实版本 JSON 里的规则：
 * 23w14a（1.20 的快照）起有 Quick Play 的单人、多人规则；1.6 起是带 --username 的选项式启动参数，
 * 后端改追加 --server / --port，只能加入服务器；再早的位置参数式两样都不支持。按年份编号的新版本都在 1.20 之后。
 */
export function quickPlayOf(mc: string): InstanceDto["quick_play"] {
  const both = { singleplayer: true, multiplayer: true };
  const legacy = { singleplayer: false, multiplayer: true };
  const snapshot = /^(\d{2})w(\d{2})[a-z]$/.exec(mc);
  if (snapshot !== null) return Number(snapshot[1]) * 100 + Number(snapshot[2]) >= 2314 ? both : legacy;
  const release = /^1\.(\d+)/.exec(mc);
  if (release === null) return both;
  const minor = Number(release[1]);
  return minor >= 20 ? both : minor >= 6 ? legacy : { singleplayer: false, multiplayer: false };
}

export function readyDto(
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
export const SHARED_BACKUPS = "*shared";

export function backupEntry(createdAt: number, kind: BackupKind, sizeBytes: number, levelName: string | null): WorldBackupDto {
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

export let instances: MockInstance[] = seedInstances();
export let pins: string[] = ["樱花生存", "1.21.1"];

/** 数据目录里的默认设置；null 为没有。配置里的开关在 mock 里恒为开。 */
interface MockTemplate {
  files: TemplateFileDto[];
  source_instance: string | null;
  saved_at: number | null;
}
export let template: MockTemplate | null = null;
export let backups: BackupBook = seedBackups();
/** 清单无法解析的备份目录。只由种子与 setMockUnreadableBackupIndexes 设定，不随快照存，刷新后回到种子。 */
export let unreadableIndexes: UnreadableBackupIndex[] = seedUnreadableIndexes();

/**
 * 换掉清单无法解析的备份目录，每项是来源名下的一个存档；给空表即一个都没有。与后端一致：找回时这些存档不列出，备份目录记进
 * unreadable；直接读写这个存档的备份清单时报 json_file_invalid。
 */
export function setMockUnreadableBackupIndexes(entries: readonly { source: WorldSourceDto; world: string }[]): void {
  unreadableIndexes = entries.map(({ source, world }) => ({ scope: source.scope === "shared" ? SHARED_BACKUPS : source.id, world }));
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

export function replaceInstances(next: MockInstance[]): void {
  instances = next;
}

export function replacePins(next: string[]): void {
  pins = next;
}

export function setTemplate(next: MockTemplate | null): void {
  template = next;
}

export function resetInstanceState(): void {
  instances = seedInstances();
  pins = ["樱花生存", "1.21.1"];
  template = null;
  backups = seedBackups();
  unreadableIndexes = seedUnreadableIndexes();
}
