import type { ClonePreviewWire, NotReadyReasonDto } from "../../../clone-upgrade";
import { IpcError } from "../../../errors";
import {
  checkInstanceName,
  LOADER_CHOICES,
  type BrokenReasonDto,
  type InstanceContentDto,
  type InstanceDto,
  type InstanceModpackDto,
  type InstallSpecDto,
  type IsolationOverride,
  type LoaderChoice,
  type UnrepairableDto,
  type WorldDto,
} from "../../../instances";
import type { MockHandlers } from "../../types";
import { mockGameDir } from "../config";
import { forgetMockLaunchRecords, mockCrashReport, mockPlayRecordsError, mockPlaySummary } from "../launch";
import { mockInstance as mockModsInstance, mockModFileCount } from "../mods";
import { type MockInstance, quickPlayOf, instances, readyDto, defaultSettings, emptyContent, MB, freeBytesOf, MOVE_MARGIN_BYTES } from "./state";
import { isolatedOf, nameOnJavaPathOf, activityOf, usedByOf, baseBusyOf, find, requireInstance, noteVersionDirData, nameCharset } from "./access";

/** 同一输入得同一串 length 位小写十六进制：每 8 位一轮 FNV-1a，各轮只靠输入前缀的轮次区分。 */
export function stableHex(text: string, length: number): string {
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
export function versionJsonUnusable(instance: MockInstance): IpcError {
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
export function mockRepairRefusal(instance: MockInstance): MockRepairRefusal | null {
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

export const recordHandlers = {
  get_name_charset: () => nameCharset,
  // 与后端一样按小写 id 的码位顺序排，不按语言区域排序。
  list_instances: () =>
    instances.map(toDto).sort((a, b) => {
      const [x, y] = [a.id.toLowerCase(), b.id.toLowerCase()];
      return x < y ? -1 : x > y ? 1 : 0;
    }),
} satisfies MockHandlers;
