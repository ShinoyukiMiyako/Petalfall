import { describe, expect, it } from "vitest";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import type { RollbackPreview } from "../../../state/queries/modpack";
import { modpackHistoryEntryDto } from "../../../test/modpack-update";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY, MODPACK_HISTORY_COPY, MODPACK_ROLLBACK_COPY } from "./copy";
import {
  historyEntryText,
  historyKind,
  historyLoaderText,
  recordHasDetails,
  rollbackConfirmReason,
  rollbackNeedsAck,
  versionLabel,
  type RollbackConfirmInput,
} from "./history-model";

const V641 = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-10-25T00:00:00Z" };
const V650 = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T00:00:00Z" };
const LOGIN_LINK = "aka.ms/remoteconnect";

/** 撤回一次中断的更新留下的记录：两端的版本之外什么都没有。 */
const bareRevert = () =>
  modpackHistoryEntryDto({
    kind: "revert",
    from: V650,
    to: V641,
    loader_from: { kind: "fabric", version: "0.16.9" },
    loader_to: { kind: "fabric", version: "0.16.9" },
    added: [],
    updated: [],
    removed: [],
    bundled_changed: [],
    soft_kept: [],
    backup_ids: [],
  });

describe("版本的称呼与记录的摘要句", () => {
  it("版本号原样；不知道的写「版本未知」；含登录地址的整段隐藏", () => {
    expect(versionLabel(V641)).toBe("6.4.1");
    expect(versionLabel(null)).toBe(MODPACK_CHANGES_COPY.versionUnknown);
    expect(versionLabel({ ...V641, version_number: null })).toBe(MODPACK_CHANGES_COPY.versionUnknown);
    expect(versionLabel({ ...V641, version_number: LOGIN_LINK })).toBe(THIRD_PARTY_COPY.hidden);
  });

  it("摘要句写来回两版，起点不知道时写「版本未知」", () => {
    expect(historyEntryText(modpackHistoryEntryDto())).toBe("6.4.1 → 6.5.0");
    expect(historyEntryText({ kind: "update", from: null, to: V650 })).toBe(`${MODPACK_CHANGES_COPY.versionUnknown} → 6.5.0`);
    expect(historyEntryText({ kind: "update", from: V641, to: { ...V650, version_number: LOGIN_LINK } })).toBe(`6.4.1 → ${THIRD_PARTY_COPY.hidden}`);
  });

  it("改用整合包的配置不换版本，只写那一版", () => {
    expect(historyEntryText({ kind: "adopt", from: V650, to: V650 })).toBe("6.5.0");
  });

  it("回到一次中断的改用配置之前：两端是同一版，只写那一版；回到中断的更新之前照写两版", () => {
    expect(historyEntryText({ kind: "revert", from: V650, to: V650 })).toBe("6.5.0");
    expect(historyEntryText(bareRevert())).toBe("6.5.0 → 6.4.1");
  });

  it("种类标签逐个对上文案，更新标强调色，认不出的种类只描边", () => {
    for (const kind of ["update", "rollback", "finish", "revert", "adopt", "unknown"] as const) expect(historyKind(kind).label).toBe(MODPACK_HISTORY_COPY.kind[kind]);
    expect(historyKind("update").tone).toBe("accent");
    expect(historyKind("rollback").tone).toBe("neutral");
    expect(historyKind("unknown").tone).toBe("outline");
  });
});

describe("加载器变化", () => {
  it("同一种加载器只换版本时只写两端的版本号", () => {
    expect(historyLoaderText(modpackHistoryEntryDto())).toBe(MODPACK_HISTORY_COPY.loader("0.16.9", "0.16.10"));
  });

  it("没变、两端都没有加载器时没有这一句", () => {
    expect(historyLoaderText({ loader_from: { kind: "fabric", version: "0.16.9" }, loader_to: { kind: "fabric", version: "0.16.9" } })).toBeNull();
    expect(historyLoaderText({ loader_from: null, loader_to: null })).toBeNull();
  });

  it("换了种类或从无到有时连同种类一起写", () => {
    expect(historyLoaderText({ loader_from: { kind: "fabric", version: "0.16.10" }, loader_to: { kind: "quilt", version: "0.27.1" } })).toBe(
      MODPACK_HISTORY_COPY.loader("Fabric 0.16.10", "Quilt 0.27.1"),
    );
    expect(historyLoaderText({ loader_from: null, loader_to: { kind: "neoforge", version: "21.1.77" } })).toBe(MODPACK_HISTORY_COPY.loader("原版", "NeoForge 21.1.77"));
  });

  it("加载器版本是整合包写的，同样过滤", () => {
    const text = historyLoaderText({ loader_from: { kind: "fabric", version: "0.16.9" }, loader_to: { kind: "fabric", version: LOGIN_LINK } });
    expect(text).toBe(MODPACK_HISTORY_COPY.loader("0.16.9", THIRD_PARTY_COPY.hidden));
  });
});

describe("展开后有没有可看的", () => {
  it("有 Mod 变更的更新记录可以展开", () => {
    expect(recordHasDetails(modpackHistoryEntryDto())).toBe(true);
  });

  it("只有两端版本的撤回记录不给展开", () => {
    expect(recordHasDetails(bareRevert())).toBe(false);
  });

  it("任一分区不空、脚本计数不为 0 或加载器换了，都算有内容", () => {
    expect(recordHasDetails({ ...bareRevert(), unlinked: ["config/a.json"] })).toBe(true);
    expect(recordHasDetails({ ...bareRevert(), scripts_changed: 2 })).toBe(true);
    expect(recordHasDetails({ ...bareRevert(), loader_to: { kind: "fabric", version: "0.16.10" } })).toBe(true);
  });
});

describe("回滚确认键", () => {
  const preview = (over: Partial<RollbackPreview> = {}): RollbackPreview => ({ from: V650, to: V641, backupId: "fo-backup-641", listing: "listed", olderMods: 3, ...over });
  const input = (over: Partial<RollbackConfirmInput> = {}): RollbackConfirmInput => ({ lock: undefined, view: "ready", pending: false, preview: preview(), acked: false, ...over });

  it("上一版不在版本列表中与确认不了时要勾选，在表里与还在读时不要", () => {
    expect(rollbackNeedsAck("unlisted")).toBe(true);
    expect(rollbackNeedsAck("unknown")).toBe(true);
    expect(rollbackNeedsAck("listed")).toBe(false);
    expect(rollbackNeedsAck("loading")).toBe(false);
  });

  it("上一版在平台上、没有占用时直接可点", () => {
    expect(rollbackConfirmReason(input())).toBeUndefined();
  });

  it("实例占用排在最前", () => {
    expect(rollbackConfirmReason(input({ lock: "正在安装", view: "loading", preview: null }))).toBe("正在安装");
  });

  it("数据还在读、读不出时各写一句", () => {
    expect(rollbackConfirmReason(input({ view: "loading", preview: null }))).toBe(MODPACK_ROLLBACK_COPY.loading);
    expect(rollbackConfirmReason(input({ view: "error", preview: null }))).toBe(MODPACK_ROLLBACK_COPY.loadFailed);
    expect(rollbackConfirmReason(input({ preview: preview({ listing: "loading" }) }))).toBe(MODPACK_ROLLBACK_COPY.loading);
  });

  it("上次的操作未完成、没有可回的上一版时不能点", () => {
    expect(rollbackConfirmReason(input({ pending: true }))).toBe(MODPACK_CARD_COPY.pendingLock);
    expect(rollbackConfirmReason(input({ preview: null }))).toBe(MODPACK_CARD_COPY.backupsNone);
  });

  it("不在表里与确认不了时，没勾不能点，勾了可以", () => {
    for (const listing of ["unlisted", "unknown"] as const) {
      expect(rollbackConfirmReason(input({ preview: preview({ listing }) }))).toBe(MODPACK_ROLLBACK_COPY.ackRequired);
      expect(rollbackConfirmReason(input({ preview: preview({ listing }), acked: true }))).toBeUndefined();
    }
  });
});
