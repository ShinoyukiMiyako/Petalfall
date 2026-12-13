// 差异摘要的纯逻辑：弹窗的方向（更新还是更换版本）、需要确认的理由写成句子并排好先后、概要几行的取值、
// 补账缺失文件与保留下来的配置的勾选与选择、确认时入队的参数、取计划失败时给哪条出路。弹窗只管画，判定都在这里。
// 版本号、游戏版本、加载器版本、路径都是第三方文字：写成纯文字的经 thirdPartyPlain，路径留给 ThirdPartyText 画。

import { LOADER_NAME } from "../../../copy/flows";
import { PACK_GATE_COPY } from "../../../copy/pack-follow";
import { thirdPartyPlain } from "../../../domain/third-party-text";
import { formatBytes, formatCount, formatIsoDate } from "../../../domain/format";
import { errorRecord, networkFailureOf, packFileUnavailableOf } from "../../../state/errors";
import { blockedFilesOf } from "../../../state/queries/discover";
import {
  GATE_RULES,
  MODPACK_SYNC_ERROR,
  type ConfirmReasonDto,
  type ModpackPlanDto,
  type ModpackVersionDto,
  type PackLineDto,
  type PlanChoicesDto,
} from "../../../state/queries/modpack";
import type { BlockedFileDto, ModpackUpdateSpec } from "../../../state/store";
import type { CheckState } from "../../../ui/Checkbox";
import { planChanges, type ChangeSet } from "./ChangeSections";
import { MODPACK_ADOPT_COPY, MODPACK_CHANGES_COPY, MODPACK_PLAN_COPY } from "./copy";

/** update：同一条线上往新走；switch：换了游戏版本或加载器，或回到更早的版本。 */
export type PlanDirection = "update" | "switch";

export function isLineChange(plan: ModpackPlanDto): boolean {
  return plan.line.change === "line";
}

export function isDowngrade(plan: ModpackPlanDto): boolean {
  return plan.reasons.some((r) => r.kind === "downgrade");
}

/**
 * 弹窗的方向。计划读到后以计划为准（换线或降级为 switch）；读到之前按卡片下拉里那一项预判，与卡上按钮写的
 * 「更新到」「换到」同一口径，标题不在计划到达时无端改字。两样都没有时按更新写。
 */
export function planDirection(plan: ModpackPlanDto | null, version: ModpackVersionDto | null): PlanDirection {
  if (plan !== null) return isLineChange(plan) || isDowngrade(plan) ? "switch" : "update";
  if (version !== null) return version.same_line && version.newer ? "update" : "switch";
  return "update";
}

/** 卡片下拉里选的那一项；版本表还没取到、或表里没有它时为 null。 */
export function versionEntry(versions: readonly ModpackVersionDto[] | undefined, versionId: string): ModpackVersionDto | null {
  if (versions === undefined) return null;
  const found = versions.find((v) => v.version.version_id === versionId);
  return found === undefined ? null : found;
}

/** 除了不变的条目，计数全为 0、也不补账：这次更新不动任何文件。 */
export function planHasNoChanges(plan: ModpackPlanDto): boolean {
  const c = plan.counts;
  return plan.backfill === null && [c.add, c.update, c.remove, c.unlink, c.adopt, c.keep].every((n) => n === 0);
}

/** 下载量：整合包文件本身加上要下载的远程文件。 */
export function planDownloadBytes(plan: ModpackPlanDto): number {
  return plan.pack_bytes + plan.download_bytes;
}

/** 版本号的称呼：经过滤；导入时不知道的写「版本未知」。 */
export function versionLabel(versionNumber: string | null): string {
  return versionNumber === null ? MODPACK_CHANGES_COPY.versionUnknown : thirdPartyPlain(versionNumber, "version");
}

/** 一条版本线：游戏版本加加载器（有版本号时带上）；没有加载器的只写游戏版本。 */
export function formatPackLine(line: PackLineDto, loaderVersion: string | null): string {
  const minecraft = thirdPartyPlain(line.minecraft, "version");
  if (line.loader === null) return minecraft;
  const loader = loaderVersion === null ? LOADER_NAME[line.loader] : `${LOADER_NAME[line.loader]} ${thirdPartyPlain(loaderVersion, "version")}`;
  return `${minecraft} · ${loader}`;
}

/** 概要里「加载器」一行：只换加载器版本时写两个版本，换线时写两条版本线；不变为 null（不画这一行）。 */
export function loaderSummary(plan: ModpackPlanDto): string | null {
  const { line } = plan;
  switch (line.change) {
    case "same":
      return null;
    case "loader_version": {
      const named = (version: string | null) => {
        if (line.to.loader === null) return versionLabel(version);
        const loader = LOADER_NAME[line.to.loader];
        return version === null ? MODPACK_PLAN_COPY.loaderNoVersion(loader) : `${loader} ${versionLabel(version)}`;
      };
      return MODPACK_PLAN_COPY.loaderChange(named(line.loader_from), named(line.loader_to));
    }
    case "line":
      return MODPACK_PLAN_COPY.loaderChange(formatPackLine(line.from, line.loader_from), formatPackLine(line.to, line.loader_to));
  }
}

/** 一条需要确认的理由：路径要经 ThirdPartyText 画，所以句子拆成路径前后两段；没有路径的理由整句在 lead。 */
export interface ReasonLine {
  key: string;
  lead: string;
  path: string | null;
  tail: string;
}

// 不会出现在文案里的占位，用来找出路径在句子里的位置
const PATH_SLOT = "\u0000";

function aroundPath(template: (path: string) => string): { lead: string; tail: string } {
  const parts = template(PATH_SLOT).split(PATH_SLOT);
  if (parts.length !== 2) throw new Error(`需要确认的理由文案里应恰好有一处路径，实际 ${parts.length - 1} 处`);
  return { lead: parts[0], tail: parts[1] };
}

function reasonLine(reason: ConfirmReasonDto): ReasonLine {
  const copy = MODPACK_PLAN_COPY.reason;
  const whole = (text: string): ReasonLine => ({ key: reason.key, lead: text, path: null, tail: "" });
  switch (reason.kind) {
    case "content":
      return { key: reason.key, path: reason.path, ...aroundPath(copy[reason.rule]) };
    case "modified_after_publish":
      return whole(copy.modifiedAfterPublish);
    case "new_uploader":
      return whole(PACK_GATE_COPY.confirmReason.newUploader);
    case "new_dependency":
      return whole(
        PACK_GATE_COPY.confirmReason.newDependency(
          thirdPartyPlain(reason.title, "project_name"),
          reason.created_at === null ? null : formatIsoDate(reason.created_at),
          formatCount(reason.downloads),
        ),
      );
    case "line_change":
      return whole(copy.lineChange(formatPackLine(reason.from, null), formatPackLine(reason.to, null)));
    case "downgrade":
      return whole(copy.downgrade);
    case "mass_delete":
      return whole(copy.massDelete(reason.removed, reason.tracked));
    case "large_download":
      return whole(copy.largeDownload(formatBytes(reason.bytes)));
  }
}

/**
 * 理由的先后：发布后被改、整合包自带的程序与来源信号（新上传者、新依赖）关乎这台电脑，排在前面；换线、降级关乎存档，其次；
 * 大量删除与下载量最后。整合包自带的文件按规则、再按路径排，新依赖按平台与工程编号排，同一份计划每次排得一样。
 */
const REASON_RANK: Readonly<Record<ConfirmReasonDto["kind"], number>> = {
  modified_after_publish: 0,
  content: 1,
  new_uploader: 2,
  new_dependency: 3,
  line_change: 4,
  downgrade: 5,
  mass_delete: 6,
  large_download: 7,
};

function compareReasons(a: ConfirmReasonDto, b: ConfirmReasonDto): number {
  const rank = REASON_RANK[a.kind] - REASON_RANK[b.kind];
  if (rank !== 0) return rank;
  if (a.kind === "content" && b.kind === "content") {
    const rule = GATE_RULES.indexOf(a.rule) - GATE_RULES.indexOf(b.rule);
    if (rule !== 0) return rule;
    return a.path < b.path ? -1 : a.path > b.path ? 1 : 0;
  }
  if (a.kind === "new_dependency" && b.kind === "new_dependency") {
    if (a.platform !== b.platform) return a.platform < b.platform ? -1 : 1;
    if (a.project_id !== b.project_id) return a.project_id < b.project_id ? -1 : 1;
    return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
  }
  return 0;
}

/** 逐条显示的理由，已排好先后。 */
export function reasonLines(plan: Pick<ModpackPlanDto, "reasons">): ReasonLine[] {
  return [...plan.reasons].sort(compareReasons).map(reasonLine);
}

/** 重算出的计划里有没有已显示的计划里没有的理由：有就要换上新计划等再次确认，不能直接入队。 */
export function hasNewReasons(shown: ModpackPlanDto, fresh: ModpackPlanDto): boolean {
  const known = new Set(shown.reasons.map((r) => r.key));
  return fresh.reasons.some((r) => !known.has(r.key));
}

// ---------------------------------------------------------------- 补账缺失的文件与保留下来的配置

export const NO_CHOICES: PlanChoicesDto = { restore_missing: [], keep_missing: [], adopt_pack: [] };

/** 补账时已不在实例里的文件；不补账时没有。 */
export function missingFiles(plan: ModpackPlanDto): readonly string[] {
  return plan.backfill === null ? [] : plan.backfill.missing;
}

/**
 * 「保留现有内容的配置」里能勾选改用整合包版本的那些：这份计划保留下来的，加上计划按 choices 已改用、排成换掉的。
 * 勾选只让文件在这两处之间挪动，按新选择重算出的计划里列表不变；按路径排好，挪动时行不换位置。
 */
export function keptFiles(plan: Pick<ModpackPlanDto, "soft_kept" | "player_replaced">, choices: PlanChoicesDto): string[] {
  const adopted = new Set(choices.adopt_pack);
  return [...plan.soft_kept, ...plan.player_replaced.filter((path) => adopted.has(path))].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

/**
 * 玩家的选择：缺失文件默认全部补回，取消勾选的（unchecked）记为保持不要；保留下来的配置默认保留，勾选的（adopted）改用
 * 整合包的版本。不在两份清单里的勾选不算。
 */
export function choicesFor(missing: readonly string[], unchecked: ReadonlySet<string>, kept: readonly string[], adopted: ReadonlySet<string>): PlanChoicesDto {
  return { restore_missing: [], keep_missing: missing.filter((path) => unchecked.has(path)), adopt_pack: kept.filter((path) => adopted.has(path)) };
}

/** 差异摘要里画的变更清单：保留下来的配置另画成可勾选的一节，按选择改用、排成换掉的那些也只在那一节里出现。 */
export function shownChanges(plan: ModpackPlanDto, choices: PlanChoicesDto): ChangeSet {
  const adopted = new Set(choices.adopt_pack);
  return { ...planChanges(plan), replaced: plan.player_replaced.filter((path) => !adopted.has(path)), kept: [] };
}

/** 两份选择是不是同一份（不计先后）：计划的摘要含选择，只有同一份选择才能沿用那份计划的摘要。 */
export function sameChoices(a: PlanChoicesDto, b: PlanChoicesDto): boolean {
  const same = (x: readonly string[], y: readonly string[]) => {
    if (x.length !== y.length) return false;
    const sortedY = [...y].sort();
    return [...x].sort().every((v, i) => v === sortedY[i]);
  };
  return same(a.restore_missing, b.restore_missing) && same(a.keep_missing, b.keep_missing) && same(a.adopt_pack, b.adopt_pack);
}

/** 「全部补回」的勾选态：一个都没取消为全选，全取消为未选，其余为半选。 */
export function restoreAllState(missing: readonly string[], unchecked: ReadonlySet<string>): CheckState {
  const kept = missing.filter((path) => unchecked.has(path)).length;
  if (kept === 0) return true;
  return kept === missing.length ? false : "mixed";
}

/** 「全部改用整合包的版本」的勾选态：全勾为全选，一个都没勾为未选，其余为半选。 */
export function adoptAllState(kept: readonly string[], adopted: ReadonlySet<string>): CheckState {
  const picked = kept.filter((path) => adopted.has(path)).length;
  if (picked === 0) return false;
  return picked === kept.length ? true : "mixed";
}

/** 一行缺失文件的复选框名称：动作加路径，读屏逐行听得出是哪个文件。 */
export function restoreLabel(path: string): string {
  return MODPACK_PLAN_COPY.missingRestore(thirdPartyPlain(path, "path"));
}

/** 一行保留下来的配置的复选框名称，口径同 restoreLabel。 */
export function adoptLabel(path: string): string {
  return MODPACK_ADOPT_COPY.one(thirdPartyPlain(path, "path"));
}

// ---------------------------------------------------------------- 入队

/** 确认后入队的参数：版本与摘要都取玩家确认的这份计划，确认过的理由交回全部 key，选择原样带上。 */
export function updateSpecOf(instanceId: string, packName: string, plan: ModpackPlanDto, choices: PlanChoicesDto): ModpackUpdateSpec {
  return {
    instanceId,
    packName,
    fromVersion: plan.from === null ? null : plan.from.version_number,
    target: { versionId: plan.target.version_id, versionNumber: plan.target.version_number },
    planDigest: plan.digest,
    confirmed: plan.reasons.map((r) => r.key),
    choices,
  };
}

const SHA512_HEX_RE = /^[0-9a-f]{128}$/i;

export type PlanPackHashStatus = "match" | "mismatch" | "unverifiable";

/**
 * 核对更新计划里的 pack_sha512 与订阅链接要求的 32 位哈希前缀：
 * 平台未提供 128 位 SHA-512（如 CurseForge 仅提供 sha1 或空串）时返回 unverifiable。
 */
export function checkPlanPackHash(planSha512: string, expectedPackHash: string | null | undefined): PlanPackHashStatus | null {
  if (expectedPackHash === undefined || expectedPackHash === null || expectedPackHash === "") return null;
  if (!SHA512_HEX_RE.test(planSha512)) return "unverifiable";
  return planSha512.toLowerCase().startsWith(expectedPackHash.toLowerCase()) ? "match" : "mismatch";
}

// ---------------------------------------------------------------- 取计划失败

/**
 * 取计划失败时的出路：offline 连不上平台，给「重试」；blocked 整合包本体需到 CurseForge 网页手动下载，打开清单认领后重试；
 * reimport 补账要的那一版平台已不提供，只能重新导入；stale 目标版本或引用文件已不可用，卡上的检查要重做；
 * isolation 版本隔离关着，去实例设置；protected 整合包要写的位置受保护，路径单独经过滤显示；其余照原文给「重试」。
 */
export type PlanFailure =
  | { kind: "offline" }
  | { kind: "blocked"; message: string; files: readonly BlockedFileDto[] }
  | { kind: "reimport"; message: string }
  | { kind: "stale"; message: string }
  | { kind: "isolation"; message: string }
  | { kind: "protected"; message: string; path: string }
  | { kind: "other"; message: string };

/** modpack_sync_protected_path 把整合包里的落点放在 detail.path；没带说明后端违反了错误契约。 */
function protectedPathOf(error: unknown): string {
  const detail = typeof error === "object" && error !== null && "detail" in error ? (error as { detail: unknown }).detail : undefined;
  const path = typeof detail === "object" && detail !== null ? (detail as Record<string, unknown>).path : undefined;
  if (typeof path !== "string") throw new Error(`${MODPACK_SYNC_ERROR.protectedPath} 没有带 detail.path：${errorRecord(error).message}`);
  return path;
}

/** message 为要显示的原文（调用方按 describeError 写好传入，这里只分出路）。 */
export function planFailure(error: unknown, message: string): PlanFailure {
  if (networkFailureOf(error) !== null) return { kind: "offline" };
  const blocked = blockedFilesOf(error);
  if (blocked !== null) return { kind: "blocked", message, files: blocked };
  const unavailable = packFileUnavailableOf(error);
  if (unavailable !== null) return { kind: "stale", message: unavailable };
  switch (errorRecord(error).code) {
    case MODPACK_SYNC_ERROR.backfillUnavailable:
      return { kind: "reimport", message };
    case MODPACK_SYNC_ERROR.versionUnavailable:
    case MODPACK_SYNC_ERROR.versionMismatch:
      return { kind: "stale", message };
    case MODPACK_SYNC_ERROR.isolationOff:
      return { kind: "isolation", message };
    case MODPACK_SYNC_ERROR.protectedPath:
      return { kind: "protected", message, path: protectedPathOf(error) };
    default:
      return { kind: "other", message };
  }
}
