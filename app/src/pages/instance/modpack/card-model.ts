// 整合包卡的取值：版本下拉的选项与默认选中、主按钮的文案与禁用原因、「更新」一行的状态、提示条的筛选与排序。
// 只做推导，不取数、不渲染。版本号这类第三方文字在这里过滤成纯文字（下拉选项与按钮只收纯文字）。

import { EXTRA_LOADER_NAME, LOADER_NAME } from "../../../copy/flows";
import { PACK_SOURCE_COPY, unreachableText } from "../../../copy/pack-source";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatBytes, formatDate } from "../../../domain/format";
import { thirdPartyPlain } from "../../../domain/third-party-text";
import type { Platform } from "../../../domain/types";
import { describeError, networkFailureOf } from "../../../state/errors";
import type { FollowLevel, ModpackSyncStatusDto, ModpackVersionDto, PackVersionRefDto, PendingApplyDto } from "../../../state/queries/modpack";
import type { ModpackUpdateCheckDto, ModpackVersionBriefDto, UnreachableReason } from "../../../state/queries/modpack-follow";
import type { ResourceResult } from "../../../state/resource";
import type { SelectOption } from "../../../ui/Select";
import { MOD_CHANNEL_LABEL } from "../copy";
import type { InstanceOps } from "../ops";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY } from "./copy";

/** 当前版本被撤下时，提示里「打开微软账户页面」打开的地址。 */
export const MSA_ACCOUNT_URL = "https://account.microsoft.com/security";

/** 同时出现的提示条至多这么多条，按优先级取前几条。 */
export const NOTICE_LIMIT = 2;

type ReleaseChannel = ModpackVersionBriefDto["release_channel"];

/** 版本的称呼：版本号经过滤；导入时不知道版本号的写「版本未知」。 */
export function versionName(version: Pick<PackVersionRefDto, "version_number"> | null): string {
  if (version === null || version.version_number === null) return MODPACK_CHANGES_COPY.versionUnknown;
  return thirdPartyPlain(version.version_number, "version");
}

// ---------------------------------------------------------------- 版本下拉

/** 版本下拉里的一项。 */
export interface VersionChoice {
  versionId: string;
  /** 过滤后的版本号。 */
  label: string;
  /** RFC 3339；不知道为 null。 */
  publishedAt: string | null;
  /** 只为当前版本补进来的一项不知道。 */
  channel: ReleaseChannel | null;
  sameLine: boolean;
  current: boolean;
  newer: boolean;
  /** 选定后交给 onPlan 的那一条；只为当前版本补进来的一项没有（选中它时不画主按钮）。 */
  target: ModpackVersionDto | null;
}

function fromVersion(dto: ModpackVersionDto): VersionChoice {
  const v = dto.version;
  return {
    versionId: v.version_id,
    label: thirdPartyPlain(v.version_number, "version"),
    publishedAt: v.date_published,
    channel: v.release_channel,
    sameLine: dto.same_line,
    current: dto.current,
    newer: dto.newer,
    target: dto,
  };
}

/**
 * 版本表还没取（打开下拉或点「检查更新」才取）时，先用检查结果里的两版：同一条线上更新的那一版、另一条线上的那一版。
 * 两版都晚于当前版本；平台上的「发布后被改」以整合包状态里记下的为准。
 */
function seedVersions(status: ModpackSyncStatusDto, check: ModpackUpdateCheckDto | undefined): ModpackVersionDto[] {
  if (check === undefined || check.kind !== "checked") return [];
  const seed = (version: ModpackVersionBriefDto, sameLine: boolean): ModpackVersionDto => ({
    version,
    same_line: sameLine,
    current: false,
    newer: true,
    modified_after_publish: status.modified_versions.includes(version.version_id),
  });
  return [...(check.newer === null ? [] : [seed(check.newer, true)]), ...(check.other_line === null ? [] : [seed(check.other_line, false)])];
}

function publishedMs(at: string, versionId: string): number {
  const ms = Date.parse(at);
  if (Number.isNaN(ms)) throw new Error(`整合包版本 ${versionId} 的发布时刻无法解析：${at}`);
  return ms;
}

/**
 * 下拉里的版本，发布时刻新到旧：版本表读到了用它，没读到先用检查结果里的版本。当前版本不在里面（平台上已撤下或收起、
 * 版本表还没取）时用整合包状态里的当前版本补一项，按发布时刻插进去；不知道发布时刻的放在最后。
 */
export function versionChoices(status: ModpackSyncStatusDto, check: ModpackUpdateCheckDto | undefined, versions: readonly ModpackVersionDto[] | null): VersionChoice[] {
  const choices = (versions === null ? seedVersions(status, check) : versions).map(fromVersion);
  const current = status.current;
  if (current === null || choices.some((c) => c.current || c.versionId === current.version_id)) return choices;
  const own: VersionChoice = {
    versionId: current.version_id,
    label: versionName(current),
    publishedAt: current.published_at,
    channel: null,
    sameLine: true,
    current: true,
    newer: false,
    target: null,
  };
  const at = current.published_at === null ? null : publishedMs(current.published_at, current.version_id);
  const index = at === null ? -1 : choices.findIndex((c) => c.publishedAt !== null && publishedMs(c.publishedAt, c.versionId) < at);
  return index < 0 ? [...choices, own] : [...choices.slice(0, index), own, ...choices.slice(index)];
}

function loaderName(loader: ModpackVersionBriefDto["loaders"][number]): string {
  return loader === "liteloader" ? EXTRA_LOADER_NAME.liteloader : LOADER_NAME[loader];
}

/** 当前版本线的组名：游戏版本与加载器，只知道其中一样时只写那一样，都不知道时不分组名。 */
function sameLineGroup(status: ModpackSyncStatusDto): string | undefined {
  const parts = [...(status.minecraft === null ? [] : [status.minecraft]), ...(status.loader === null ? [] : [LOADER_NAME[status.loader.kind]])];
  return parts.length === 0 ? undefined : parts.join(" · ");
}

const CHANNEL_TAG: Readonly<Record<ReleaseChannel, string | null>> = { release: null, beta: MOD_CHANNEL_LABEL.beta, alpha: MOD_CHANNEL_LABEL.alpha };

function choiceHint(choice: VersionChoice): string | undefined {
  const tag = choice.channel === null ? null : CHANNEL_TAG[choice.channel];
  const parts = [
    ...(choice.current ? [MODPACK_CARD_COPY.optionCurrent] : []),
    ...(choice.publishedAt === null ? [] : [formatDate(publishedMs(choice.publishedAt, choice.versionId))]),
    ...(tag === null ? [] : [tag]),
  ];
  return parts.length === 0 ? undefined : parts.join(" · ");
}

/** 下拉选项：同一条线的一组在前，其他线一组在后，组内保持发布时刻新到旧。 */
export function versionOptions(choices: readonly VersionChoice[], status: ModpackSyncStatusDto): SelectOption<string>[] {
  const same = sameLineGroup(status);
  const option = (c: VersionChoice, group: string | undefined): SelectOption<string> => ({ value: c.versionId, label: c.label, hint: choiceHint(c), group });
  return [
    ...choices.filter((c) => c.sameLine).map((c) => option(c, same)),
    ...choices.filter((c) => !c.sameLine).map((c) => option(c, MODPACK_CARD_COPY.groupOtherLine)),
  ];
}

/** 默认选中检查结果里同一条线上更新的那一版；没有时选当前版本；连当前版本都不知道时不选。 */
export function defaultChoice(choices: readonly VersionChoice[], check: ModpackUpdateCheckDto | undefined): string | null {
  const newer = check !== undefined && check.kind === "checked" && check.newer !== null ? check.newer.version_id : null;
  if (newer !== null && choices.some((c) => c.versionId === newer)) return newer;
  const current = choices.find((c) => c.current);
  return current === undefined ? null : current.versionId;
}

/** 玩家选过且仍在选项里的那一项，否则是默认选中的那一项。 */
export function selectedChoice(choices: readonly VersionChoice[], picked: string | null, check: ModpackUpdateCheckDto | undefined): VersionChoice | null {
  const id = picked !== null && choices.some((c) => c.versionId === picked) ? picked : defaultChoice(choices, check);
  const found = choices.find((c) => c.versionId === id);
  return found === undefined ? null : found;
}

/** 同一条线上更新的版本写「更新到」，更旧的与其他线的写「换到」。 */
export function planLabel(choice: VersionChoice): string {
  return choice.sameLine && choice.newer ? MODPACK_CARD_COPY.updateTo(choice.label) : MODPACK_CARD_COPY.switchTo(choice.label);
}

/** 估算文字宽度用的权重：全角字符按两个半角算。只用来挑最宽的一条，真实宽度仍由排版决定。 */
function labelWeight(text: string): number {
  let weight = 0;
  for (const ch of text) weight += ch.charCodeAt(0) >= 0x2e80 ? 2 : 1;
  return weight;
}

/**
 * 主按钮换字时叠在同一格里的候选：此刻这条与估算最宽的一条。整合包的版本可达上百个，不必每条都叠进按钮里，
 * 宽度取两者中较宽的，换选项时按钮不变宽。当前版本那项不画主按钮，不占宽度。
 */
export function planLabelOptions(choices: readonly VersionChoice[], current: string): string[] {
  const widest = choices.filter((c) => !c.current).map(planLabel).reduce((a, b) => (labelWeight(b) > labelWeight(a) ? b : a), current);
  return [...new Set([current, widest])];
}

/** 更新与回到上一版此刻不能点的原因：实例的锁与损坏、上次的整合包操作未完成、关了版本隔离。能点为 undefined。 */
export function updateBlockReason(ops: Pick<InstanceOps, "modpackUpdateReason">, status: Pick<ModpackSyncStatusDto, "pending">, inst: Pick<InstanceSummary, "isolated">): string | undefined {
  if (ops.modpackUpdateReason !== undefined) return ops.modpackUpdateReason;
  if (status.pending !== null) return MODPACK_CARD_COPY.pendingLock;
  return inst.isolated === false ? MODPACK_CARD_COPY.notIsolated : undefined;
}

/** 继续完成与回到中断前的版本此刻不能点的原因：未完成本身就是它们要处理的，不算。 */
export function finishBlockReason(ops: Pick<InstanceOps, "modpackUpdateReason">, inst: Pick<InstanceSummary, "isolated">): string | undefined {
  if (ops.modpackUpdateReason !== undefined) return ops.modpackUpdateReason;
  return inst.isolated === false ? MODPACK_CARD_COPY.notIsolated : undefined;
}

/** 主按钮：文案按所选版本，点了把 target 交给 onPlan。选的就是当前版本时没有可换的，不画（null）。 */
export function planButton(choice: VersionChoice, blocked: string | undefined): { label: string; target: ModpackVersionDto; disabledReason: string | undefined } | null {
  if (choice.current || choice.target === null) return null;
  return { label: planLabel(choice), target: choice.target, disabledReason: blocked };
}

// ---------------------------------------------------------------- 「更新」一行

export type CheckLine =
  | { kind: "checking" }
  | { kind: "off" }
  | { kind: "up_to_date" }
  | { kind: "newer"; version: string }
  | { kind: "missing" }
  | { kind: "offline" }
  | { kind: "unreachable"; reason: UnreachableReason }
  | { kind: "malware" }
  | { kind: "failed"; message: string };

export interface CheckState {
  line: CheckLine;
  /** 状态行下写的检查时刻；没有可写的（没查过、这次没查成）为 null。 */
  checkedAt: number | null;
}

/**
 * 此刻还算数的检查结果：查不到当前版本与检出恶意只说检查时的那一版，换过版本后不能算到现在这一版头上，按没有结果处理；
 * 没带版本号的不知道说的是哪一版，同样不算。其余结果原样给出。
 */
function currentCheck(status: Pick<ModpackSyncStatusDto, "current">, check: ModpackUpdateCheckDto | undefined): ModpackUpdateCheckDto | undefined {
  if (check === undefined || (check.kind !== "current_missing" && check.kind !== "platform_malware")) return check;
  return status.current !== null && check.version_id === status.current.version_id ? check : undefined;
}

/** 一份检查结果在「更新」一行写什么；后端按盘上的记录回报不检查时没有可写的状态。 */
function fromCheck(check: ModpackUpdateCheckDto): CheckState | null {
  switch (check.kind) {
    case "not_checked":
      return null;
    case "current_missing":
      return { line: { kind: "missing" }, checkedAt: check.checked_at_ms };
    case "checked":
      return {
        line: check.newer === null ? { kind: "up_to_date" } : { kind: "newer", version: thirdPartyPlain(check.newer.version_number, "version") },
        checkedAt: check.checked_at_ms,
      };
    case "unreachable":
      return { line: { kind: "unreachable", reason: check.reason }, checkedAt: null };
    case "platform_malware":
      return { line: { kind: "malware" }, checkedAt: check.checked_at_ms };
  }
}

/**
 * 「更新」一行。on：此刻订阅着检查（跟随级别不是不跟随，或玩家点过「检查更新」）；eligible：实例此刻该不该查（见 checksModpackUpdate）。
 * 订阅着时按检查的资源写，重查期间写正在检查、时刻留着上一次的；不跟随又没点过时写已关闭；此刻不该查（正在更新、损坏）时
 * 写这次会话里已知的结果，没有就不写这一行。留着的结果说的是换之前那一版时同样按没有处理（见 currentCheck）。
 */
export function checkState(
  status: Pick<ModpackSyncStatusDto, "current">,
  on: boolean,
  eligible: boolean,
  update: ResourceResult<ModpackUpdateCheckDto>,
  known: ModpackUpdateCheckDto | undefined,
): CheckState | null {
  if (on) {
    if (update.status === "loading") return { line: { kind: "checking" }, checkedAt: null };
    if (update.status === "error") {
      // 出错时不写上次检查的时刻：状态行已写明这次没查成，旁边再写某时查过会与它打架
      const line: CheckLine = networkFailureOf(update.error) !== null ? { kind: "offline" } : { kind: "failed", message: describeError(update.error) };
      return { line, checkedAt: null };
    }
    const own = currentCheck(status, update.data);
    if (own === undefined) return update.refreshing ? { line: { kind: "checking" }, checkedAt: null } : null;
    const shown = fromCheck(own);
    if (shown === null) return null;
    return update.refreshing ? { line: { kind: "checking" }, checkedAt: shown.checkedAt } : shown;
  }
  if (eligible) return { line: { kind: "off" }, checkedAt: null };
  const own = currentCheck(status, known);
  return own === undefined ? null : fromCheck(own);
}

export type CheckTone = "accent" | "warn" | "danger";

export function checkLineText(line: CheckLine, platform: Platform = "modrinth"): string {
  switch (line.kind) {
    case "checking":
      return MODPACK_CARD_COPY.checking;
    case "off":
      return MODPACK_CARD_COPY.checkOff;
    case "up_to_date":
      return MODPACK_CARD_COPY.upToDate;
    case "newer":
      return MODPACK_CARD_COPY.available(line.version);
    case "missing":
      return PACK_SOURCE_COPY.currentMissing(platform);
    case "offline":
      return PACK_SOURCE_COPY.checkFailed(platform);
    case "unreachable":
      return unreachableText(platform, line.reason);
    case "malware":
      return PACK_SOURCE_COPY.platformMalwareTitle;
    case "failed":
      return line.message;
  }
}

export function checkLineTone(line: CheckLine): CheckTone | null {
  switch (line.kind) {
    case "newer":
      return "accent";
    case "missing":
    case "offline":
    case "unreachable":
      return "warn";
    case "malware":
    case "failed":
      return "danger";
    default:
      return null;
  }
}

/**
 * 卡头下的红色提示在场时，状态行的文字省不省：未找到与检出恶意说的就是提示里那件事，不重复。重查期间也省，
 * 「检查更新」按钮自己在转，结果多半照旧，只为这一会儿添一行会让下面的内容上下跳。其余几种提示里没写，照常显示。
 */
export function checkLineCovered(line: CheckLine, danger: boolean): boolean {
  return danger && (line.kind === "missing" || line.kind === "malware" || line.kind === "checking");
}

/** 状态行换字时叠在同一格里的候选：固定的几句加上此刻这句（带版本号或后端原文）。 */
export function checkLineOptions(line: CheckLine, platform: Platform = "modrinth"): string[] {
  const fixed = [
    MODPACK_CARD_COPY.checking,
    MODPACK_CARD_COPY.upToDate,
    PACK_SOURCE_COPY.checkFailed(platform),
    MODPACK_CARD_COPY.checkOff,
    PACK_SOURCE_COPY.currentMissing(platform),
  ];
  return [...new Set([...fixed, checkLineText(line, platform)])];
}

// ---------------------------------------------------------------- 其余几行

/** 备份占用：总字节与旧版本数；一点都没有时写暂无备份。 */
export function backupsText(status: Pick<ModpackSyncStatusDto, "backups">): string {
  const { total_bytes: total, pack } = status.backups;
  return total === 0 ? MODPACK_CARD_COPY.backupsNone : MODPACK_CARD_COPY.backups(formatBytes(total), pack.length);
}

/** 清除备份此刻不能点的原因：写不了实例记录时、上次的整合包操作未完成时（撤回要用备份区里移出的文件）。 */
export function clearBlockReason(ops: Pick<InstanceOps, "settingsReason">, status: Pick<ModpackSyncStatusDto, "pending">): string | undefined {
  if (ops.settingsReason !== undefined) return ops.settingsReason;
  return status.pending === null ? undefined : MODPACK_CARD_COPY.pendingLock;
}

/** 跟随级别的选项：这一步只能设不跟随与提示；读到自动（更新的版本写下的）时补一项只作显示。 */
export function followOptions(level: FollowLevel): SelectOption<FollowLevel>[] {
  const settable: SelectOption<FollowLevel>[] = [
    { value: "none", label: MODPACK_CARD_COPY.follow.none, hint: MODPACK_CARD_COPY.followHint.none },
    { value: "prompt", label: MODPACK_CARD_COPY.follow.prompt, hint: MODPACK_CARD_COPY.followHint.prompt },
  ];
  return level === "auto" ? [...settable, { value: "auto", label: MODPACK_CARD_COPY.follow.auto, disabled: true }] : settable;
}

/** 未完成的那次操作从哪版到哪版，入队收尾任务时交给任务详情；版本号原样给出，由状态层过滤。 */
export function pendingVersions(pending: PendingApplyDto): { pendingFrom: string | null; pendingTo: string | null } {
  return { pendingFrom: pending.from === null ? null : pending.from.version_number, pendingTo: pending.to.version_number };
}

// ---------------------------------------------------------------- 提示条

export type CardNotice =
  | { kind: "unfinished"; pending: PendingApplyDto }
  | { kind: "platform_malware" }
  | { kind: "not_isolated" }
  | { kind: "taken_down" }
  | { kind: "content_changed" }
  | { kind: "unlisted" }
  | { kind: "other_line"; version: ModpackVersionBriefDto };

/** 当前版本被检出恶意：只认说的就是当前版本的那份检查结果。 */
function flaggedMalware(status: ModpackSyncStatusDto, check: ModpackUpdateCheckDto | undefined): boolean {
  return currentCheck(status, check)?.kind === "platform_malware";
}

/** 当前版本被撤下：检查时整个工程或当前版本已查不到，或状态里记着的下架信号指向整个工程或当前版本。 */
function takenDown(status: ModpackSyncStatusDto, check: ModpackUpdateCheckDto | undefined): boolean {
  if (currentCheck(status, check)?.kind === "current_missing") return true;
  const signal = status.delisted;
  if (signal === null) return false;
  if (signal.kind === "project") return true;
  return signal.kind === "version" && status.current !== null && signal.version_id === status.current.version_id;
}

/**
 * 卡上的提示条，按优先级：未完成 > 检出恶意 > 关了版本隔离 > 当前版本被撤下 > 发布后内容被改 > 作者收起 > 其他线有更新的版本，
 * 至多取前两条。检出恶意时不再出撤下：两条给的是同一套账户安全建议。check 是卡此刻显示的那份检查结果（没有为 undefined）。
 */
export function cardNotices(status: ModpackSyncStatusDto, inst: Pick<InstanceSummary, "isolated">, check: ModpackUpdateCheckDto | undefined): CardNotice[] {
  const current = status.current;
  const malware = flaggedMalware(status, check);
  const all: (CardNotice | null)[] = [
    status.pending === null ? null : { kind: "unfinished", pending: status.pending },
    malware ? { kind: "platform_malware" } : null,
    inst.isolated === false ? { kind: "not_isolated" } : null,
    !malware && takenDown(status, check) ? { kind: "taken_down" } : null,
    current !== null && status.modified_versions.includes(current.version_id) ? { kind: "content_changed" } : null,
    check !== undefined && check.kind === "checked" && !check.current_listed ? { kind: "unlisted" } : null,
    check !== undefined && check.kind === "checked" && check.other_line !== null ? { kind: "other_line", version: check.other_line } : null,
  ];
  return all.filter((n): n is CardNotice => n !== null).slice(0, NOTICE_LIMIT);
}

/** 关系到账户安全的提示：放在卡头正下方，不排在卡底等人滚下去才看见。 */
export function isDangerNotice(notice: CardNotice): boolean {
  return notice.kind === "platform_malware" || notice.kind === "taken_down";
}

/** 其他线那条提示：列出那一版面向的游戏版本（经过滤），后接第一个加载器名。 */
export function otherLineText(version: ModpackVersionBriefDto): string {
  const games = version.game_versions.map((v) => thirdPartyPlain(v, "version"));
  const loader = version.loaders.length === 0 ? null : loaderName(version.loaders[0]);
  if (games.length === 0 && loader === null) throw new Error(`版本 ${version.version_id} 既没有游戏版本也没有加载器标签，不会落在另一条版本线上`);
  return MODPACK_CARD_COPY.otherLine(games, loader);
}

/** 未完成提示的正文：从哪版到哪版时中断；改用整合包的配置不换版本，只说是哪种操作。 */
export function unfinishedBody(pending: PendingApplyDto): string {
  if (pending.kind === "adopt") return MODPACK_CARD_COPY.unfinishedAdoptBody;
  return MODPACK_CARD_COPY.unfinishedBody(versionName(pending.from), versionName(pending.to));
}

// ---------------------------------------------------------------- 头图标签

/**
 * 头图上当前版本的警示标签：被平台标记为恶意代码优先于被撤下，都没有为 null。与卡上的两条红色提示同一口径，
 * 检查结果说的是换之前那一版时不算。
 */
export function packAlert(status: ModpackSyncStatusDto, check: ModpackUpdateCheckDto | undefined): "malware" | "taken_down" | null {
  if (flaggedMalware(status, check)) return "malware";
  return takenDown(status, check) ? "taken_down" : null;
}
