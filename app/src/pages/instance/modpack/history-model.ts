// 更新记录、回到上一版与改用整合包配置的纯函数：记录一行的摘要句与种类标签、展开后有没有可看的、回滚与改用的确认键
// 此刻为什么不能点。
// 版本号与加载器版本是整合包作者写的第三方文字，拼进句子之前一律经 thirdPartyPlain 过滤。

import { LOADER_NAME } from "../../../copy/flows";
import { thirdPartyPlain } from "../../../domain/third-party-text";
import type { HistoryKind, ModpackHistoryEntryDto, PackVersionRefDto, RollbackListing, RollbackPreview } from "../../../state/queries/modpack";
import type { TagTone } from "../../../ui/Tag";
import { recordChanges, type ChangeSet } from "./ChangeSections";
import { MODPACK_ADOPT_COPY, MODPACK_CARD_COPY, MODPACK_CHANGES_COPY, MODPACK_HISTORY_COPY, MODPACK_ROLLBACK_COPY } from "./copy";

/** 版本的称呼：版本号经过滤；导入时不知道的版本号写「版本未知」，那是数据本就可缺，不是读不出。 */
export function versionLabel(version: PackVersionRefDto | null): string {
  if (version === null || version.version_number === null) return MODPACK_CHANGES_COPY.versionUnknown;
  return thirdPartyPlain(version.version_number, "version");
}

/**
 * 记录一行的摘要句「6.4.1 → 6.5.0」；回到中断前的记录 from 是中断时的目标，to 是回到的版本，照原样写。两端是同一版时只写
 * 那一版：改用整合包的配置不换版本，回到一次中断的改用配置之前也是，写成「6.5.1 → 6.5.1」读不出意思。
 */
export function historyEntryText(entry: Pick<ModpackHistoryEntryDto, "kind" | "from" | "to">): string {
  if (entry.kind === "adopt" || entry.from?.version_id === entry.to.version_id) return versionLabel(entry.to);
  return MODPACK_HISTORY_COPY.entry(versionLabel(entry.from), versionLabel(entry.to));
}

/** 更新是往前走，标强调色；回滚、收尾都是回到或补完某一版，改用配置不换版本，都不另上色；认不出的种类只描边。 */
const KIND_TONE: Readonly<Record<HistoryKind, TagTone>> = {
  update: "accent",
  rollback: "neutral",
  finish: "neutral",
  revert: "neutral",
  adopt: "neutral",
  unknown: "outline",
};

export function historyKind(kind: HistoryKind): { label: string; tone: TagTone } {
  return { label: MODPACK_HISTORY_COPY.kind[kind], tone: KIND_TONE[kind] };
}

type RecordLoader = ModpackHistoryEntryDto["loader_from"];

/** 加载器种类与版本；没有加载器（纯资源的整合包）写原版。 */
function loaderFull(loader: RecordLoader): string {
  if (loader === null) return LOADER_NAME.vanilla;
  return `${LOADER_NAME[loader.kind]} ${thirdPartyPlain(loader.version, "version")}`;
}

/**
 * 加载器变化那一句；没变为 null。同一种加载器只换了版本时只写两端的版本号，换了种类（或从无到有）时连同种类一起写。
 */
export function historyLoaderText(entry: Pick<ModpackHistoryEntryDto, "loader_from" | "loader_to">): string | null {
  const from = entry.loader_from;
  const to = entry.loader_to;
  if (from === null && to === null) return null;
  if (from !== null && to !== null && from.kind === to.kind) {
    if (from.version === to.version) return null;
    return MODPACK_HISTORY_COPY.loader(thirdPartyPlain(from.version, "version"), thirdPartyPlain(to.version, "version"));
  }
  return MODPACK_HISTORY_COPY.loader(loaderFull(from), loaderFull(to));
}

/** 变更清单里一个分区都画不出来。 */
export function changeSetEmpty(changes: ChangeSet): boolean {
  const lists = [changes.added, changes.updated, changes.removed, changes.bundled, changes.replaced, changes.kept, changes.withheld, changes.reenabled, changes.unlinked];
  return changes.scripts === 0 && lists.every((list) => list.length === 0);
}

/**
 * 展开后有没有可看的：变更清单里有不空的分区、加载器换了，或留着服主写的更新说明。回到中断前的记录常常只有两端的版本，
 * 那一行不给展开。
 */
export function recordHasDetails(entry: ModpackHistoryEntryDto): boolean {
  return !changeSetEmpty(recordChanges(entry)) || historyLoaderText(entry) !== null || entry.update_notes !== null;
}

/** 上一版已不在版本列表中，或连不上平台确认不了：两种都要勾「仍然回到此版本」才能确认（勾了后端就不再核对）。 */
export function rollbackNeedsAck(listing: RollbackListing): boolean {
  return listing === "unlisted" || listing === "unknown";
}

export interface RollbackConfirmInput {
  /** 实例此刻不能回滚的原因（安装、补全、改名这类占用）；能做为 undefined。 */
  lock: string | undefined;
  /** 整合包状态、版本表与更新记录：还在读、有读不出的、都读到了。 */
  view: "loading" | "error" | "ready";
  /** 上次的整合包操作还没处理完：后端会以 modpack_sync_pending 拒绝回滚。 */
  pending: boolean;
  /** 读到之后的预览；没有可回的上一版为 null。 */
  preview: RollbackPreview | null;
  /** 勾了「仍然回到此版本」。 */
  acked: boolean;
}

/** 回滚确认键此刻不能点的原因，能点为 undefined。先看实例占用，再看数据，最后看要不要勾选。 */
export function rollbackConfirmReason(input: RollbackConfirmInput): string | undefined {
  if (input.lock !== undefined) return input.lock;
  if (input.view === "loading") return MODPACK_ROLLBACK_COPY.loading;
  if (input.view === "error") return MODPACK_ROLLBACK_COPY.loadFailed;
  if (input.pending) return MODPACK_CARD_COPY.pendingLock;
  const preview = input.preview;
  if (preview === null) return MODPACK_CARD_COPY.backupsNone;
  if (preview.listing === "loading") return MODPACK_ROLLBACK_COPY.loading;
  if (rollbackNeedsAck(preview.listing) && !input.acked) return MODPACK_ROLLBACK_COPY.ackRequired;
  return undefined;
}

export interface AdoptConfirmInput {
  /** 实例此刻不能改动的原因（占用、上次的整合包操作未完成、关了版本隔离）；能做为 undefined。 */
  lock: string | undefined;
  /** 可改用的配置与整合包状态：还在读、有读不出的、都读到了。 */
  view: "loading" | "error" | "ready";
  /** 勾了几个。 */
  picked: number;
}

/** 改用确认键此刻不能点的原因，能点为 undefined。先看实例占用，再看数据，最后看勾没勾。 */
export function adoptConfirmReason(input: AdoptConfirmInput): string | undefined {
  if (input.lock !== undefined) return input.lock;
  if (input.view === "loading") return MODPACK_ADOPT_COPY.loading;
  if (input.view === "error") return MODPACK_ADOPT_COPY.loadFailed;
  if (input.picked === 0) return MODPACK_ADOPT_COPY.selectRequired;
  return undefined;
}
