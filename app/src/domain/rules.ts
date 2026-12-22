// 校验与推算：实例名、离线用户名、崩溃一键尝试的内存目标、Java 主版本、本机 Java 的自动挑选、整合包没导入完、加载器未识别、跟随全局时的版本隔离、
// 代理服务器的主机与端口。
// 纯函数，页面、流程、启动入口与状态层共用同一份。

import { INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE, MODPACK_REIMPORT_COPY, OFFLINE_NAME_COPY } from "../copy/flows";
import { checkProxyHost, normalizeProxyHost, PROXY_PORT_RANGE, type ProxyHostRule } from "../ipc/config";
import { checkInstanceName, ILLEGAL_NAME_CHARS, INSTANCE_NAME_MAX_UNITS, unreadableNameChar } from "../ipc/instances";
import type { JavaInstallationDto } from "../ipc/java";
import type { ExtraLoaderKind, InstanceSummary, Settings } from "./adapt";
import type { LoaderKind } from "./types";

// ---------------------------------------------------------------- 实例名

/**
 * 实例名校验，返回第一条不满足的错误；全部满足为 null。规则与后端落盘前的校验逐条一致（大小写不敏感的重名、
 * Windows 保留名、结尾的点与空格、Java 读不了的字符）。改名时 currentId 传实例自己的 id，只改大小写不算重名；改名与复制时
 * onJavaPath 传现有实例的 nameOnJavaPath，为 false 时 Java 读不了的字符不拦，由 instanceNameNote 提示。
 */
export function instanceNameError(name: string, existingIds: readonly string[], currentId: string | null = null, onJavaPath = true): string | null {
  const rule = checkInstanceName(name, existingIds, currentId, onJavaPath);
  if (rule === null) return null;
  if (rule !== "unreadable") return INSTANCE_NAME_ERROR[rule];
  const ch = unreadableNameChar(name);
  if (ch === null) throw new Error(`「${name}」判为 Java 读不了，却没有读不了的字符`);
  return INSTANCE_NAME_UNREADABLE.error(ch);
}

/**
 * 改名与复制时，名字含 Java 读不了的字符却不拦（nameOnJavaPath 为 false）的提示，别的情形为 null。没隔离的现在能启动，开启版本
 * 隔离后就启动不了；隔离读不出来的（已损坏、设置读不出）说不准，它们修好之后名字多半就在交给 Java 的路径上，不能说成现在没事。
 */
export function instanceNameNote(name: string, inst: Pick<InstanceSummary, "nameOnJavaPath" | "isolated">): string | null {
  const ch = inst.nameOnJavaPath ? null : unreadableNameChar(name);
  if (ch === null) return null;
  return inst.isolated === null ? INSTANCE_NAME_UNREADABLE.unsure(ch) : INSTANCE_NAME_UNREADABLE.note(ch);
}

/** 后备名自己也是 Java 读不了的字时用它：中文界面配别的语言的系统，「整合包」整个用不了。 */
const ASCII_FALLBACK_NAME = "Instance";

/** 按 UTF-16 码元截到上限（与校验的计法一致），不切开代理对：放不下整个字就整个不要。 */
function fitUnits(name: string, maxUnits: number): string {
  let out = "";
  for (const ch of name) {
    if (out.length + ch.length > maxUnits) break;
    out += ch;
  }
  return out;
}

const trimEdges = (name: string): string => name.replace(/^[\s.]+/u, "").replace(/[\s.]+$/u, "");

function cleanName(raw: string): string {
  const replaced = [...raw].map((ch) => (ILLEGAL_NAME_CHARS.includes(ch) || /\p{Cc}/u.test(ch) || unreadableNameChar(ch) !== null ? " " : ch)).join("");
  let name = trimEdges(fitUnits(trimEdges(replaced.replace(/ {2,}/g, " ")), INSTANCE_NAME_MAX_UNITS));
  // 设备名（CON、NUL、COM1…）带扩展名时，在后面追加什么都还是保留名；点换成空格后不再带扩展名，追加序号就能避开
  if (checkInstanceName(name, []) === "reserved") name = trimEdges(name.replace(/\./g, " ").replace(/ {2,}/g, " "));
  return name;
}

/**
 * 把外来的名称（整合包名等）整理成能直接提交的默认实例名。Windows 不允许的字符、控制字符与 Java 读不了的字符换成空格、
 * 连续空格并成一个，去掉开头与结尾的点和空白，按长度上限截断；整理完什么都不剩时用 fallback。与现有实例不分大小写重名，
 * 或本身是 Windows 保留的设备名时，依次追加「 2」「 3」…，追加之后仍不超过上限：截短的是名字本身，序号不截。
 */
export function defaultInstanceName(raw: string, existingIds: readonly string[], fallback: string): string {
  const candidates = [raw, fallback, ...(unreadableNameChar(fallback) === null ? [] : [ASCII_FALLBACK_NAME])];
  const base = candidates.map(cleanName).find((name) => name !== "");
  if (base === undefined) throw new Error(`默认实例名的后备名「${fallback}」整理后是空的`);
  // 序号候选不会撞上别的规则，只可能与现有实例重名，所以最多试到现有实例数 + 1 个序号就一定有空位
  for (let n = 1; n <= existingIds.length + 2; n++) {
    const suffix = n === 1 ? "" : ` ${n}`;
    const candidate = `${trimEdges(fitUnits(base, INSTANCE_NAME_MAX_UNITS - suffix.length))}${suffix}`;
    if (checkInstanceName(candidate, existingIds) === null) return candidate;
  }
  throw new Error(`给「${raw}」找不到可用的默认实例名`);
}

// ---------------------------------------------------------------- 离线用户名

/** 与后端 validate_username 的长度上限一致（1.20.3 起游戏本身的限制），按字符计，不按字节。 */
export const OFFLINE_NAME_MAX_CHARS = 16;
/** 少于这个长度多数服务器会拒绝，只提醒不阻止。 */
export const OFFLINE_NAME_MIN_RECOMMENDED = 3;

export type OfflineNameRule = "empty" | "too_long" | "quote" | "duplicate" | "space_or_non_ascii" | "non_standard" | "too_short" | "ok";

export interface OfflineNameCheck {
  /** error 不能提交；warn 能提交但给提醒；ok 通过。 */
  level: "error" | "warn" | "ok";
  rule: OfflineNameRule;
  message: string;
}

const STANDARD_NAME = /^[A-Za-z0-9_]*$/;
/** 与后端 player_name_has_rejected_char 同一条线：码元在 ! 到 ~ 之外，增补平面字符的两个码元都算。 */
const SPACE_OR_NON_ASCII = /[^!-~]/;

/**
 * 离线用户名校验。错误优先于提醒，同级按「空、超长、双引号、重名」与「空格或非 ASCII、其他符号、过短」的顺序取第一条。
 * 不去首尾空白：后端按原样保存，首尾的空格同样要提醒。重名在全部账户里不分大小写比较。
 */
export function validateOfflineName(name: string, existingNames: readonly string[]): OfflineNameCheck {
  const length = [...name].length;
  if (length === 0) return { level: "error", rule: "empty", message: OFFLINE_NAME_COPY.empty };
  if (length > OFFLINE_NAME_MAX_CHARS) return { level: "error", rule: "too_long", message: OFFLINE_NAME_COPY.tooLong };
  if (name.includes('"')) return { level: "error", rule: "quote", message: OFFLINE_NAME_COPY.quote };
  const folded = name.toLowerCase();
  if (existingNames.some((other) => other.toLowerCase() === folded)) return { level: "error", rule: "duplicate", message: OFFLINE_NAME_COPY.duplicate };
  if (SPACE_OR_NON_ASCII.test(name)) return { level: "warn", rule: "space_or_non_ascii", message: OFFLINE_NAME_COPY.spaceOrNonAscii };
  if (!STANDARD_NAME.test(name)) return { level: "warn", rule: "non_standard", message: OFFLINE_NAME_COPY.nonStandard };
  if (length < OFFLINE_NAME_MIN_RECOMMENDED) return { level: "warn", rule: "too_short", message: OFFLINE_NAME_COPY.tooShort };
  return { level: "ok", rule: "ok", message: OFFLINE_NAME_COPY.ok };
}

// ---------------------------------------------------------------- 崩溃一键尝试：内存

const GB = 1024;
/** 上限的对齐步长，与内存滑杆的步长一致。 */
const MEMORY_CAP_STEP_MB = 512;
/** 内存不足时往上加的量：在当前值上加 2 GB 再向上取整到整 GB。 */
const MEMORY_STEP_UP_MB = 2048;
/** 分配失败时往下调的量与下限。 */
const MEMORY_STEP_DOWN_MB = 2048;
const MEMORY_FLOOR_MB = 2048;

/** 调整上限：物理内存总量，向下取整到 512 MB（与内存滑杆的最大值、自动分配的封顶同一条线）。 */
export function memoryCapMb(physicalMb: number): number {
  return Math.floor(physicalMb / MEMORY_CAP_STEP_MB) * MEMORY_CAP_STEP_MB;
}

export type MemoryTarget = { kind: "raise"; targetMb: number; capMb: number } | { kind: "at_cap"; capMb: number };

/** 内存不足时的调整目标：T = min(ceil((C + 2048) / 1024) × 1024, Cap)；T ≤ C 时不给调整按钮。 */
export function memoryTarget(currentMb: number, physicalMb: number): MemoryTarget {
  const capMb = memoryCapMb(physicalMb);
  const targetMb = Math.min(Math.ceil((currentMb + MEMORY_STEP_UP_MB) / GB) * GB, capMb);
  return targetMb > currentMb ? { kind: "raise", targetMb, capMb } : { kind: "at_cap", capMb };
}

/** 堆分配不到（不是不够用）时 64 位 Java 的调低目标。 */
export function memoryLowerTarget(currentMb: number): number {
  return Math.max(MEMORY_FLOOR_MB, currentMb - MEMORY_STEP_DOWN_MB);
}

const HEAP_RESERVE_FAILURE = /could not reserve enough space for object heap|insufficient memory for the java runtime/i;

/** 命中行说明 JVM 连初始堆都分配不到：问题是剩余内存或 32 位地址空间，而不是游戏用得多。 */
export function isHeapReserveFailure(matchedLine: string): boolean {
  return HEAP_RESERVE_FAILURE.test(matchedLine);
}

// ---------------------------------------------------------------- 崩溃一键尝试：加载器版本

/**
 * 「版本不符」命中行里要求加载器版本的写法，与后端 crash.rs 的 GAME_VERSION_MISMATCH 对应：Fabric Loader 的英文与中文说明、
 * Quilt Loader 的说明、两者不翻译的原因行，以及 Forge 与 NeoForge 的依赖报错。
 * forge、neoforge 的实际版本写 [MISSING] 是 Mod 做给另一种加载器的（NeoForge 上装了 Forge 的 Mod），换版本没用，不算；
 * fml 不登记成 Mod，版本不够时也写 [MISSING]，照算。
 */
const LOADER_REQUIREMENT =
  /\(fabricloader\), but only the wrong version|\(fabricloader\) 的 .*不对|of quilt_loader, which is missing|\{depends (?:fabricloader|quilt_loader) @|mod id: 'fml', requested by:|mod id: '(?:forge|neoforge)', requested by:(?!.*actual version: '\[missing\]')/i;
/** Fabric Loader 把几条原因写在同一行里：其中有要求别的游戏版本的，只换加载器还是起不来。 */
const GAME_REQUIREMENT = /\{depends minecraft @/i;
/** Forge 与 NeoForge 的依赖报错里，要求的加载器版本下界与实际版本。 */
const FORGE_VERSIONS = /mod id: '(forge|neoforge)', requested by: '[^']*', expected range: '[[(](\d+(?:\.\d+)*)[^']*', actual version: '(\d+(?:\.\d+)*)/i;

/**
 * 要求的加载器属于别的游戏版本。Forge 的主版本、NeoForge 的前两段跟着游戏版本走（Forge 47 对应 1.20.1，NeoForge 21.1 对应 1.21.1），
 * 这几段不同时，当前游戏版本下没有满足要求的加载器可换。Mod 的游戏版本范围写得宽时，日志里只有加载器这一条要求。
 */
function wantsLoaderOfAnotherGame(matchedLine: string): boolean {
  const match = FORGE_VERSIONS.exec(matchedLine);
  if (match === null) return false;
  const wanted = match[2].split(".");
  const actual = match[3].split(".");
  const segments = Math.min(match[1].toLowerCase() === "forge" ? 1 : 2, wanted.length, actual.length);
  return wanted.slice(0, segments).some((part, i) => part !== actual[i]);
}

/** 命中行要求的是当前游戏版本的另一个加载器版本，而不是别的游戏版本。同一次报错里两种都有时，后端指到的是要求游戏版本的那一行。 */
export function requiresLoaderVersion(matchedLine: string): boolean {
  return LOADER_REQUIREMENT.test(matchedLine) && !GAME_REQUIREMENT.test(matchedLine) && !wantsLoaderOfAnotherGame(matchedLine);
}

// ---------------------------------------------------------------- 崩溃一键尝试：Java

/** class file version 与 Java 主版本相差 44（52 是 Java 8，65 是 Java 21）。 */
const CLASS_FILE_VERSION_OFFSET = 44;
const CLASS_FILE_VERSION = /class file version (\d+)/i;
const JAVA_MAJOR = /^java (\d+)$/i;

/** 从诊断 detail（「class file version 65」，或加载器写明的「java 21」）推算要求的 Java 主版本；对不上为 null。 */
export function javaMajorFromDetail(detail: string | null): number | null {
  if (detail === null) return null;
  const classFile = CLASS_FILE_VERSION.exec(detail);
  if (classFile !== null) return Number(classFile[1]) - CLASS_FILE_VERSION_OFFSET;
  const named = JAVA_MAJOR.exec(detail);
  return named === null ? null : Number(named[1]);
}

// ---------------------------------------------------------------- 崩溃一键尝试：图形 API

/** 这个游戏版本能在 Vulkan 与 OpenGL 之间选图形 API：26.3 起（含它的快照与预发布版）。读不出版本、版本号认不出的不算。 */
export function hasGraphicsApi(mcVersion: string | null): boolean {
  const match = mcVersion === null ? null : /^(\d+)\.(\d+)/.exec(mcVersion);
  if (match === null) return false;
  const [year, drop] = [Number(match[1]), Number(match[2])];
  return year > 26 || (year === 26 && drop >= 3);
}

// ---------------------------------------------------------------- 本机 Java 的自动挑选

function compareJavaVersion(a: JavaInstallationDto["version"], b: JavaInstallationDto["version"]): number {
  return a.major - b.major || a.minor - b.minor || a.security - b.security || a.patch - b.patch || a.build - b.build;
}

/** 运行时文件齐全。后端挑选先滤掉不完整的，前端推断「自动会选哪个、缺哪个主版本、托管的装没装」时同样跳过它们，两边才说得一致。 */
export function runtimeComplete(runtime: JavaInstallationDto): boolean {
  return runtime.missing_files.length === 0;
}

/** 与后端 select_for_major 同一条规则：主版本相等、文件齐全的候选里先挑 64 位、再挑版本号最高的；一个都没有为 null。 */
export function bestLocalRuntime(runtimes: readonly JavaInstallationDto[], major: number): JavaInstallationDto | null {
  return runtimes
    .filter((r) => r.version.major === major && runtimeComplete(r))
    .reduce<JavaInstallationDto | null>((acc, r) => {
      if (acc === null) return r;
      if (r.is_64bit !== acc.is_64bit) return r.is_64bit ? r : acc;
      return compareJavaVersion(r.version, acc.version) > 0 ? r : acc;
    }, null);
}

// ---------------------------------------------------------------- 整合包没导入完

/**
 * 整合包导入半途而废的实例：缺的是整合包里的 Mod 与配置，补全只补原版文件与加载器，补不回来，
 * 后端对它的补全一律报错。所以各处不给「修复」入口，改给「重新导入」与「删除」。
 */
export function needsReimport(inst: Pick<InstanceSummary, "status" | "incomplete">): boolean {
  return inst.status === "broken" && inst.incomplete !== null && inst.incomplete.kind === "modpack";
}

// ---------------------------------------------------------------- 补全修不好

/**
 * 点修复（补全游戏文件）能不能把实例修好：整合包没导入完的、后端说补全修不好的（版本 JSON 缺失或损坏又没记下当初装的是什么，
 * 或版本 JSON 读不出来），补全一律被拒，入口不该承诺「补全后就能启动」。只回答修不修得好，不管此刻排不排得上：实例或基底正忙由
 * instance-locks 判定。
 */
export function canRepair(inst: Pick<InstanceSummary, "status" | "incomplete" | "unrepairableReason">): boolean {
  return !needsReimport(inst) && inst.unrepairableReason === null;
}

/**
 * 补全修不好时给玩家的那一句；修得好为 null，与 canRepair 一一对应。整合包没导入完的一律说前端的重新导入说明：
 * 后端在它版本 JSON 不可用时也报一句原因，措辞与标点和前端的略有出入，先判它，同一种情况才不会随版本 JSON 在不在说成两样。
 * 其余是后端给的原因原文，可能已带句末标点或跟着一句提示，不改写。
 */
export function repairRefusal(inst: Pick<InstanceSummary, "status" | "incomplete" | "unrepairableReason">): string | null {
  if (needsReimport(inst)) return MODPACK_REIMPORT_COPY.note;
  return inst.unrepairableReason;
}

/** 补全修不好的实例剩下的出路。rename 的 to 是要改成的名字。 */
export type RepairExit = { kind: "reimport" } | { kind: "rescan" } | { kind: "rename"; to: string } | { kind: "delete" };

/**
 * 补全修不好的实例剩下的出路，实例库与实例详情页共用这一份；修得好或没坏为 null，与 canRepair、repairRefusal 一一对应。
 * 整合包没导入完的先判，与 repairRefusal 同理：缺的 Mod 与配置只有重新导入补得回来。版本 JSON 读不出来的文件可能完好，
 * 放开占用或修好权限后重新扫描就读得出来（带着未完成标记的还要再修复一次），不该引导玩家删掉它。目录里有一份改个名就认得出的版本 JSON 时给改名，其余只剩删除。
 */
export function repairExit(inst: Pick<InstanceSummary, "status" | "incomplete" | "unrepairableReason" | "unrepairableKind" | "renameTo">): RepairExit | null {
  if (repairRefusal(inst) === null) return null;
  if (needsReimport(inst)) return { kind: "reimport" };
  if (inst.unrepairableKind === "unreadable") return { kind: "rescan" };
  if (inst.renameTo !== null) return { kind: "rename", to: inst.renameTo };
  return { kind: "delete" };
}

// ---------------------------------------------------------------- 加载器未识别

/**
 * 界面上能说出口的主加载器；未识别为 null。版本 JSON 缺失或读不出来时，后端不给加载器也不给游戏版本，摘要里的 loader 落在原版，
 * 那不是读出来的结论。这样的实例在补全、导入期间状态是安装中，盘上仍没有版本 JSON，同样算未识别。
 * 版本 JSON 完好、只是没装完的原版实例有游戏版本；就绪的实例读过版本 JSON，认不出游戏版本也还是原版。
 */
export function recognizedLoader(inst: Pick<InstanceSummary, "status" | "loader" | "mcVersion">): LoaderKind | null {
  return inst.status !== "ready" && inst.loader === "vanilla" && inst.mcVersion === null ? null : inst.loader;
}

// ---------------------------------------------------------------- 重新安装加载器

/**
 * 这个实例的加载器能原样装回。LiteLoader 与叠在别的加载器上的 OptiFine 是外部安装器写进来的，装不了，重装也会把它们丢掉；
 * 单独安装的 OptiFine 正式版装回同一版，预览版与读不出版本号的不在可安装的列表里。占位项的目录还没落盘。与后端的判定是同一件事，
 * 读不出版本号这类只有盘上才看得出的情况由后端报不可补全。
 */
export function canReinstallLoader(inst: Pick<InstanceSummary, "loader" | "extraLoaders" | "placeholder">): boolean {
  if (inst.placeholder) return false;
  if (inst.loader === "vanilla") {
    if (inst.extraLoaders.length !== 1) return false;
    const [only] = inst.extraLoaders;
    // 版本形如 1.20.1_HD_U_I6；预览版是 1.20.1_HD_U_I7_pre1
    return only.kind === "optifine" && only.version !== null && /^[^_]+_HD_U_[A-Za-z0-9.]+$/.test(only.version);
  }
  return inst.extraLoaders.length === 0;
}

/**
 * 装着的 OptiFine 或 LiteLoader：升级游戏版本与安装加载器都装不回它们，后端预检按 external_loader 拦下，入口据此直接给出原因，
 * 不必等预检。两个都装着时取版本 JSON 里先探出的那个，与后端同序；都没有为 null。
 */
export function externalLoader(inst: Pick<InstanceSummary, "extraLoaders">): ExtraLoaderKind | null {
  return inst.extraLoaders.length === 0 ? null : inst.extraLoaders[0].kind;
}

/** 上次的安装或补全败在加载器自带的库上：补全补不回来，修复入口要明说是重新安装加载器。 */
export function lostLoaderLibrary(inst: Pick<InstanceSummary, "incomplete">): boolean {
  return inst.incomplete !== null && inst.incomplete.error !== null && inst.incomplete.error.code === "loader_library_missing";
}

// ---------------------------------------------------------------- 自动备份

export type AutoBackupOutcome = "runs" | "off" | "skipped";

/**
 * 这一局游戏退出时会不会自动备份。备份由产品自己在游戏退出时做，「游戏启动后」选了关闭时它那时已经不在了，开关开着也不会发生。
 * 有进行中的任务时关闭降级为最小化，那一局其实还会备份；这里按不会算：说少了只是多一句提醒，说多了玩家就没了备份。
 */
export function autoBackupOutcome(afterLaunch: Settings["afterLaunch"], auto: boolean): AutoBackupOutcome {
  if (!auto) return "off";
  return afterLaunch === "close" ? "skipped" : "runs";
}

// ---------------------------------------------------------------- 版本隔离

export type IsolationPolicyName = Settings["isolationPolicy"];

/**
 * 跟随全局时按全局策略与实例类型推断是否隔离，与后端判定同一张表：加载器（含 OptiFine、LiteLoader）算模组版本，
 * 版本类型不是 release 算非正式版。后端另有一条「版本目录的 mods 或 saves 里有内容就强制隔离」，前端看不到目录，不参与推断。
 */
export function isolationByPolicy(policy: IsolationPolicyName, inst: Pick<InstanceSummary, "loader" | "extraLoaders" | "releaseType">): boolean {
  const modded = inst.loader !== "vanilla" || inst.extraLoaders.length > 0;
  const nonRelease = inst.releaseType !== "release";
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

// ---------------------------------------------------------------- 代理服务器

type ProxyPortProblem = "not_number" | "out_of_range";

export interface ProxyServerCheck {
  /** 规整后的主机（去掉首尾空白与 IPv6 的方括号）；没填或不合法时为 null。 */
  host: string | null;
  /** 没填或不合法时为 null。 */
  port: number | null;
  hostProblem: ProxyHostRule | null;
  portProblem: ProxyPortProblem | null;
}

/**
 * 代理服务器主机、端口两格的校验，规则与后端一致（主机见 ipc 的 checkProxyHost）。没填的格不算错，值为 null，由调用方拦住提交。
 * 端口只认十进制数字：后端收的是整数，「80.5」「-1」在这里就要拦下，不能交给数字转换。
 */
export function checkProxyServer(hostText: string, portText: string): ProxyServerCheck {
  const host = normalizeProxyHost(hostText);
  const hostProblem = checkProxyHost(hostText);

  const digits = portText.trim();
  let portProblem: ProxyPortProblem | null = null;
  if (digits !== "") {
    const port = Number(digits);
    if (!/^\d+$/.test(digits)) portProblem = "not_number";
    else if (port < PROXY_PORT_RANGE.min || port > PROXY_PORT_RANGE.max) portProblem = "out_of_range";
  }

  return {
    host: hostProblem === null && host !== "" ? host : null,
    port: portProblem === null && digits !== "" ? Number(digits) : null,
    hostProblem,
    portProblem,
  };
}

// ---------------------------------------------------------------- 下载限速

/** 设置页按 MB/s 填，与任务行的速度读数同一种 MB：1024 × 1024 字节。 */
const MIB = 1024 * 1024;

/** 下载速度上限的取值范围，MB/s。后端按换算后的字节/秒校验同一个范围。 */
export const SPEED_LIMIT_MB = { min: 0.1, max: 1000 } as const;

/** 存下的上限（字节/秒）在输入框里的写法：MB/s，最多两位小数，去掉末尾的零。 */
export function speedLimitField(bytesPerSecond: number): string {
  return String(Number((bytesPerSecond / MIB).toFixed(2)));
}

/** 输入框里的字换成字节/秒；不是十进制数或超出范围时为 null。 */
export function parseSpeedLimit(text: string): number | null {
  const trimmed = text.trim();
  if (!/^(\d+(\.\d*)?|\.\d+)$/.test(trimmed)) return null;
  const mb = Number(trimmed);
  if (mb < SPEED_LIMIT_MB.min || mb > SPEED_LIMIT_MB.max) return null;
  return Math.round(mb * MIB);
}
