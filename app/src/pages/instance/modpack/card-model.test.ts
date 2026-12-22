import { describe, expect, it } from "vitest";
import { PACK_SOURCE_COPY, unreachableText } from "../../../copy/pack-source";
import { THIRD_PARTY_COPY } from "../../../copy/third-party";
import { formatDate } from "../../../domain/format";
import { IpcError } from "../../../ipc/errors";
import type { ModpackUpdateCheckDto, ModpackVersionBriefDto } from "../../../state/queries/modpack-follow";
import type { ModpackSyncStatusDto, ModpackVersionDto } from "../../../state/queries/modpack";
import type { ResourceResult } from "../../../state/resource";
import { modpackSyncStatusDto, modpackUpdateCheckDto, modpackVersionDto } from "../../../test/modpack-update";
import {
  backupsText,
  cardNotices,
  checkLineCovered,
  checkLineOptions,
  checkLineText,
  checkLineTone,
  checkState,
  clearBlockReason,
  defaultChoice,
  finishBlockReason,
  followOptions,
  isDangerNotice,
  NOTICE_LIMIT,
  otherLineText,
  packAlert,
  pendingVersions,
  planButton,
  planLabel,
  planLabelOptions,
  selectedChoice,
  unfinishedBody,
  updateBlockReason,
  versionChoices,
  versionName,
  versionOptions,
  type VersionChoice,
} from "./card-model";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY } from "./copy";

/** 冒充性字样经过滤后的样子：每个字换成遮挡符，后接「作者写的名称」。 */
const MASKED_MICROSOFT = `${THIRD_PARTY_COPY.mask.repeat("Microsoft".length)}（${THIRD_PARTY_COPY.authored}）`;

function brief(over: Partial<ModpackVersionBriefDto>): ModpackVersionBriefDto {
  return { ...modpackVersionDto().version, ...over };
}

function listed(versionId: string, versionNumber: string, publishedAt: string, over: Partial<ModpackVersionDto> = {}): ModpackVersionDto {
  return modpackVersionDto({ version: brief({ version_id: versionId, version_number: versionNumber, date_published: publishedAt }), ...over });
}

/** 平台上的版本表（新到旧）：6.6.0 测试版、6.5.0、当前的 6.4.1、6.3.0，另一条线上的 7.0.0。 */
const VERSIONS: ModpackVersionDto[] = [
  listed("fo-700", "7.0.0", "2026-11-28T00:00:00Z", { same_line: false, newer: true, version: brief({ version_id: "fo-700", version_number: "7.0.0", date_published: "2026-11-28T00:00:00Z", game_versions: ["1.21.4"] }) }),
  listed("fo-660-beta", "6.6.0-beta.1", "2026-11-25T00:00:00Z", { version: brief({ version_id: "fo-660-beta", version_number: "6.6.0-beta.1", date_published: "2026-11-25T00:00:00Z", release_channel: "beta" }) }),
  listed("fo-650", "6.5.0", "2026-11-20T00:00:00Z"),
  listed("fo-641", "6.4.1", "2026-10-25T00:00:00Z", { current: true, newer: false }),
  listed("fo-630", "6.3.0", "2026-09-01T00:00:00Z", { newer: false }),
];

function ready<T>(data: T, refreshing = false): ResourceResult<T> {
  return { status: "ready", data, error: null, refreshing, reload: () => undefined, refresh: () => undefined };
}

function failed<T>(error: Error): ResourceResult<T> {
  return { status: "error", data: undefined, error, refreshing: false, reload: () => undefined, refresh: () => undefined };
}

function loading<T>(): ResourceResult<T> {
  return { status: "loading", data: undefined, error: null, refreshing: false, reload: () => undefined, refresh: () => undefined };
}

const ids = (choices: readonly VersionChoice[]) => choices.map((c) => c.versionId);

function choiceOf(choices: readonly VersionChoice[], id: string): VersionChoice {
  const found = choices.find((c) => c.versionId === id);
  if (found === undefined) throw new Error(`选项里没有 ${id}`);
  return found;
}

describe("版本的称呼", () => {
  it("版本号经过滤；不知道版本号或没有版本时写版本未知", () => {
    expect(versionName({ version_number: "6.4.1" })).toBe("6.4.1");
    expect(versionName({ version_number: "Microsoft" })).toBe(MASKED_MICROSOFT);
    expect(versionName({ version_number: null })).toBe(MODPACK_CHANGES_COPY.versionUnknown);
    expect(versionName(null)).toBe(MODPACK_CHANGES_COPY.versionUnknown);
  });
});

describe("版本下拉的选项", () => {
  it("版本表读到了：照版本表，当前版本已在表里不再补", () => {
    const choices = versionChoices(modpackSyncStatusDto(), modpackUpdateCheckDto(), VERSIONS);
    expect(ids(choices)).toEqual(["fo-700", "fo-660-beta", "fo-650", "fo-641", "fo-630"]);
    expect(choiceOf(choices, "fo-641").current).toBe(true);
    expect(choiceOf(choices, "fo-650").target).toBe(VERSIONS[2]);
  });

  it("版本表还没取：先放检查结果里同一条线与其他线的两版，再按发布时刻补上当前版本", () => {
    const other = brief({ version_id: "fo-700", version_number: "7.0.0", date_published: "2026-11-28T00:00:00Z", game_versions: ["1.21.4"] });
    const status = modpackSyncStatusDto({ modified_versions: ["fo-650"] });
    const choices = versionChoices(status, modpackUpdateCheckDto({ other_line: other }), null);
    // 7.0.0 发布得最晚排在最前；当前的 6.4.1 晚于其余都早，排在最后
    expect(ids(choices)).toEqual(["fo-650", "fo-700", "fo-641"]);
    const newer = choiceOf(choices, "fo-650");
    expect([newer.sameLine, newer.newer, newer.current]).toEqual([true, true, false]);
    // 发布后被改以状态里记下的为准
    expect(newer.target?.modified_after_publish).toBe(true);
    expect(choiceOf(choices, "fo-700").sameLine).toBe(false);
    const current = choiceOf(choices, "fo-641");
    expect([current.current, current.newer, current.target, current.channel]).toEqual([true, false, null, null]);
  });

  it("当前版本不在版本表里（已撤下或收起）：按发布时刻插进去；不知道发布时刻的放最后", () => {
    const withoutCurrent = VERSIONS.filter((v) => v.version.version_id !== "fo-641");
    expect(ids(versionChoices(modpackSyncStatusDto(), undefined, withoutCurrent))).toEqual(["fo-700", "fo-660-beta", "fo-650", "fo-641", "fo-630"]);
    const unknownTime = modpackSyncStatusDto({ current: { version_id: "fo-641", version_number: null, name: null, published_at: null } });
    const choices = versionChoices(unknownTime, undefined, withoutCurrent);
    expect(ids(choices)).toEqual(["fo-700", "fo-660-beta", "fo-650", "fo-630", "fo-641"]);
    expect(choiceOf(choices, "fo-641").label).toBe(MODPACK_CHANGES_COPY.versionUnknown);
  });

  it("没有检查结果、不知道当前版本、版本表也没取时一项都没有", () => {
    expect(versionChoices(modpackSyncStatusDto({ current: null }), undefined, null)).toEqual([]);
    // 检查结果说找不到当前版本时，没有可放的更新版本
    expect(ids(versionChoices(modpackSyncStatusDto(), { kind: "current_missing", checked_at_ms: 1 }, null))).toEqual(["fo-641"]);
  });

  it("版本号经过滤后作选项文字", () => {
    const choices = versionChoices(modpackSyncStatusDto(), undefined, [listed("fo-x", "Microsoft", "2026-11-29T00:00:00Z")]);
    expect(choiceOf(choices, "fo-x").label).toBe(MASKED_MICROSOFT);
  });

  it("同一条线一组在前、组名是游戏版本与加载器；其他线一组在后；提示写当前版本、发布日期与测试版、预览版", () => {
    const status = modpackSyncStatusDto();
    const options = versionOptions(versionChoices(status, undefined, VERSIONS), status);
    expect(options.map((o) => [o.value, o.group])).toEqual([
      ["fo-660-beta", "1.21.1 · Fabric"],
      ["fo-650", "1.21.1 · Fabric"],
      ["fo-641", "1.21.1 · Fabric"],
      ["fo-630", "1.21.1 · Fabric"],
      ["fo-700", MODPACK_CARD_COPY.groupOtherLine],
    ]);
    const hint = (id: string) => options.find((o) => o.value === id)?.hint;
    // 日期按本机时区写，期望值同样经 formatDate 得出
    const day = (at: string) => formatDate(Date.parse(at));
    expect(hint("fo-660-beta")).toBe(`${day("2026-11-25T00:00:00Z")} · 测试版`);
    expect(hint("fo-641")).toBe(`${MODPACK_CARD_COPY.optionCurrent} · ${day("2026-10-25T00:00:00Z")}`);
    expect(hint("fo-650")).toBe(day("2026-11-20T00:00:00Z"));
    const alpha = versionOptions(versionChoices(status, undefined, [listed("fo-a", "7.1.0-alpha", "2026-11-30T00:00:00Z", { version: brief({ version_id: "fo-a", version_number: "7.1.0-alpha", date_published: "2026-11-30T00:00:00Z", release_channel: "alpha" }) })]), status);
    expect(alpha[0].hint).toBe(`${day("2026-11-30T00:00:00Z")} · 预览版`);
  });

  it("只知道游戏版本或加载器时组名只写那一样，都不知道时不分组名", () => {
    const choices = versionChoices(modpackSyncStatusDto(), undefined, [VERSIONS[2]]);
    expect(versionOptions(choices, modpackSyncStatusDto({ loader: null }))[0].group).toBe("1.21.1");
    expect(versionOptions(choices, modpackSyncStatusDto({ minecraft: null }))[0].group).toBe("Fabric");
    expect(versionOptions(choices, modpackSyncStatusDto({ minecraft: null, loader: null }))[0].group).toBeUndefined();
  });

  it("发布时刻无法解析时报错", () => {
    const status = modpackSyncStatusDto();
    expect(() => versionOptions(versionChoices(status, undefined, [listed("fo-bad", "6.9.0", "不是时刻")]), status)).toThrow("fo-bad");
  });
});

describe("默认选中与主按钮", () => {
  const status = modpackSyncStatusDto();
  const choices = versionChoices(status, modpackUpdateCheckDto(), VERSIONS);

  it("默认选检查结果里同一条线上更新的那一版，没有时选当前版本，当前版本也不知道时不选", () => {
    expect(defaultChoice(choices, modpackUpdateCheckDto())).toBe("fo-650");
    expect(defaultChoice(choices, modpackUpdateCheckDto({ newer: null }))).toBe("fo-641");
    expect(defaultChoice(choices, undefined)).toBe("fo-641");
    expect(defaultChoice([], modpackUpdateCheckDto())).toBeNull();
  });

  it("玩家选过且还在选项里的用它，否则回到默认", () => {
    expect(selectedChoice(choices, "fo-630", modpackUpdateCheckDto())?.versionId).toBe("fo-630");
    expect(selectedChoice(choices, "fo-gone", modpackUpdateCheckDto())?.versionId).toBe("fo-650");
    expect(selectedChoice([], null, undefined)).toBeNull();
  });

  it("同一条线上更新的写「更新到」，更旧的与其他线的写「换到」", () => {
    expect(planLabel(choiceOf(choices, "fo-650"))).toBe("更新到 6.5.0");
    expect(planLabel(choiceOf(choices, "fo-630"))).toBe("换到 6.3.0");
    expect(planLabel(choiceOf(choices, "fo-700"))).toBe("换到 7.0.0");
  });

  it("主按钮叠放的候选只有此刻这条与估算最宽的一条", () => {
    expect(planLabelOptions(choices, "更新到 6.5.0")).toEqual(["更新到 6.5.0", "更新到 6.6.0-beta.1"]);
    expect(planLabelOptions(choices, "更新到 6.6.0-beta.1")).toEqual(["更新到 6.6.0-beta.1"]);
    expect(planLabelOptions([], "换到 6.4.1")).toEqual(["换到 6.4.1"]);
  });

  it("主按钮的候选不算当前版本那项：它最长也不占宽度", () => {
    const longCurrent = listed("fo-641", "6.4.1-hotfix-2026.10", "2026-10-25T00:00:00Z", { current: true, newer: false });
    expect(planLabelOptions(versionChoices(status, undefined, [VERSIONS[2], longCurrent]), "更新到 6.5.0")).toEqual(["更新到 6.5.0"]);
  });

  it("选的是当前版本时不画主按钮，实例挡着也一样；选了别的版本时带上挡着的原因", () => {
    expect(planButton(choiceOf(choices, "fo-650"), undefined)).toEqual({ label: "更新到 6.5.0", target: VERSIONS[2], disabledReason: undefined });
    expect(planButton(choiceOf(choices, "fo-650"), "实例正忙")).toEqual({ label: "更新到 6.5.0", target: VERSIONS[2], disabledReason: "实例正忙" });
    expect(planButton(choiceOf(choices, "fo-641"), undefined)).toBeNull();
    expect(planButton(choiceOf(choices, "fo-641"), "实例正忙")).toBeNull();
    // 只为当前版本补进来的一项同样不画
    expect(planButton(choiceOf(versionChoices(status, undefined, null), "fo-641"), undefined)).toBeNull();
  });

  it("更新与回滚依次看实例的锁、未完成、关了版本隔离", () => {
    const pending = modpackSyncStatusDto({ pending: { kind: "update", from: null, to: { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null }, created_at: 1 } });
    expect(updateBlockReason({ modpackUpdateReason: "正在补全" }, pending, { isolated: false })).toBe("正在补全");
    expect(updateBlockReason({ modpackUpdateReason: undefined }, pending, { isolated: false })).toBe(MODPACK_CARD_COPY.pendingLock);
    expect(updateBlockReason({ modpackUpdateReason: undefined }, status, { isolated: false })).toBe(MODPACK_CARD_COPY.notIsolated);
    // 隔离读不出（null）不在这里挡，交给后端报
    expect(updateBlockReason({ modpackUpdateReason: undefined }, status, { isolated: null })).toBeUndefined();
    expect(updateBlockReason({ modpackUpdateReason: undefined }, status, { isolated: true })).toBeUndefined();
  });

  it("继续完成与回到中断前的版本不看未完成本身", () => {
    expect(finishBlockReason({ modpackUpdateReason: "正在补全" }, { isolated: true })).toBe("正在补全");
    expect(finishBlockReason({ modpackUpdateReason: undefined }, { isolated: false })).toBe(MODPACK_CARD_COPY.notIsolated);
    expect(finishBlockReason({ modpackUpdateReason: undefined }, { isolated: true })).toBeUndefined();
  });
});

describe("「更新」状态行", () => {
  const AT = 1_700_000_000_000;
  const checked = modpackUpdateCheckDto({ checked_at_ms: AT });
  const status = modpackSyncStatusDto();

  it("订阅着：读取中写正在检查；有新版本写版本号与时刻；没有写已是最新", () => {
    expect(checkState(status, true, true, loading(), undefined)).toEqual({ line: { kind: "checking" }, checkedAt: null });
    expect(checkState(status, true, true, ready(checked), undefined)).toEqual({ line: { kind: "newer", version: "6.5.0" }, checkedAt: AT });
    expect(checkState(status, true, true, ready(modpackUpdateCheckDto({ newer: null, checked_at_ms: AT })), undefined)).toEqual({ line: { kind: "up_to_date" }, checkedAt: AT });
  });

  it("重查期间写正在检查，时刻留着上一次的", () => {
    expect(checkState(status, true, true, ready(checked, true), undefined)).toEqual({ line: { kind: "checking" }, checkedAt: AT });
  });

  it.each<[string, ModpackUpdateCheckDto]>([
    ["查不到换之前那一版", { kind: "current_missing", checked_at_ms: AT, version_id: "fo-650" }],
    ["没带版本号的查不到", { kind: "current_missing", checked_at_ms: AT }],
    ["换之前那一版检出恶意", { kind: "platform_malware", checked_at_ms: AT, version_id: "fo-650" }],
  ])("换过版本，留着的结果是%s：不写状态，重查期间只写正在检查、不写旧的时刻", (_label, stale) => {
    expect(checkState(status, true, true, ready(stale), undefined)).toBeNull();
    expect(checkState(status, true, true, ready(stale, true), undefined)).toEqual({ line: { kind: "checking" }, checkedAt: null });
    expect(checkState(status, false, false, loading(), stale)).toBeNull();
  });

  it("网络层失败写无法连接；别的错误写原文；都不写时刻", () => {
    const offline = new IpcError("mod_platform_failed", "无法连接到 api.modrinth.com", { network: "connect" });
    expect(checkState(status, true, true, failed(offline), undefined)).toEqual({ line: { kind: "offline" }, checkedAt: null });
    const broken = new IpcError("mod_platform_failed", "Modrinth 返回的版本列表无法解析");
    expect(checkState(status, true, true, failed(broken), undefined)).toEqual({ line: { kind: "failed", message: "Modrinth 返回的版本列表无法解析" }, checkedAt: null });
  });

  it("当前版本查不到写未找到；后端回报不检查时没有这一行", () => {
    expect(checkState(status, true, true, ready<ModpackUpdateCheckDto>({ kind: "current_missing", checked_at_ms: AT, version_id: "fo-641" }), undefined)).toEqual({ line: { kind: "missing" }, checkedAt: AT });
    expect(checkState(status, true, true, ready<ModpackUpdateCheckDto>({ kind: "not_checked" }), undefined)).toBeNull();
  });

  it("不跟随又没点过「检查更新」：写已关闭，不看已知的结果", () => {
    expect(checkState(status, false, true, loading(), checked)).toEqual({ line: { kind: "off" }, checkedAt: null });
  });

  it("此刻不该查（正在更新、损坏）：写这次会话里已知的结果，没有就不写", () => {
    expect(checkState(status, false, false, loading(), checked)).toEqual({ line: { kind: "newer", version: "6.5.0" }, checkedAt: AT });
    expect(checkState(status, false, false, loading(), undefined)).toBeNull();
  });

  it("各种状态的文字、色调与叠放候选", () => {
    expect(checkLineText({ kind: "checking" })).toBe(MODPACK_CARD_COPY.checking);
    expect(checkLineText({ kind: "off" })).toBe(MODPACK_CARD_COPY.checkOff);
    expect(checkLineText({ kind: "up_to_date" })).toBe(MODPACK_CARD_COPY.upToDate);
    expect(checkLineText({ kind: "newer", version: "6.5.0" })).toBe("有新版本 6.5.0");
    expect(checkLineText({ kind: "missing" })).toBe("在 Modrinth 上未找到当前版本");
    expect(checkLineText({ kind: "missing" }, "curseforge")).toBe("在 CurseForge 上未找到当前版本");
    expect(checkLineText({ kind: "offline" })).toBe(PACK_SOURCE_COPY.checkFailed("modrinth"));
    expect(checkLineText({ kind: "unreachable", reason: "key_missing" }, "curseforge")).toBe(unreachableText("curseforge", "key_missing"));
    expect(checkLineText({ kind: "malware" }, "curseforge")).toBe(PACK_SOURCE_COPY.platformMalwareTitle);
    expect(checkLineText({ kind: "failed", message: "原文" })).toBe("原文");
    expect(checkLineTone({ kind: "newer", version: "6.5.0" })).toBe("accent");
    expect(checkLineTone({ kind: "offline" })).toBe("warn");
    expect(checkLineTone({ kind: "unreachable", reason: "key_missing" })).toBe("warn");
    expect(checkLineTone({ kind: "missing" })).toBe("warn");
    expect(checkLineTone({ kind: "malware" })).toBe("danger");
    expect(checkLineTone({ kind: "failed", message: "原文" })).toBe("danger");
    expect(checkLineTone({ kind: "up_to_date" })).toBeNull();
    const options = checkLineOptions({ kind: "newer", version: "6.5.0" });
    expect(options).toContain("有新版本 6.5.0");
    expect(options).toContain(MODPACK_CARD_COPY.checking);
    expect(new Set(checkLineOptions({ kind: "checking" })).size).toBe(checkLineOptions({ kind: "checking" }).length);
  });

  it("检查结果返回 unreachable 或 platform_malware 时的状态推导", () => {
    expect(checkState(status, true, true, ready<ModpackUpdateCheckDto>({ kind: "unreachable", checked_at_ms: AT, reason: "key_rejected" }), undefined)).toEqual({
      line: { kind: "unreachable", reason: "key_rejected" },
      checkedAt: null,
    });
    expect(checkState(status, true, true, ready<ModpackUpdateCheckDto>({ kind: "platform_malware", checked_at_ms: AT, version_id: "fo-641" }), undefined)).toEqual({
      line: { kind: "malware" },
      checkedAt: AT,
    });
  });
});

describe("红色提示在场时的状态行", () => {
  it("未找到、检出恶意与重查期间省掉文字；没有红色提示时照写", () => {
    for (const kind of ["missing", "malware", "checking"] as const) {
      expect(checkLineCovered({ kind }, true)).toBe(true);
      expect(checkLineCovered({ kind }, false)).toBe(false);
    }
  });

  it("新版本、离线与已关闭检查在提示里没写，照常显示", () => {
    expect(checkLineCovered({ kind: "newer", version: "6.5.0" }, true)).toBe(false);
    expect(checkLineCovered({ kind: "offline" }, true)).toBe(false);
    expect(checkLineCovered({ kind: "off" }, true)).toBe(false);
  });
});

describe("其余几行", () => {
  it("备份占用：没有时写暂无备份，有时写总量与旧版本数", () => {
    expect(backupsText(modpackSyncStatusDto())).toBe(MODPACK_CARD_COPY.backupsNone);
    const backups: ModpackSyncStatusDto["backups"] = {
      pack: [
        { backup_id: "b1", version: { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null }, bytes: 1024 * 1024, created_at: 1 },
        { backup_id: "b2", version: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null }, bytes: 1024 * 1024, created_at: 2 },
      ],
      player_bytes: 512 * 1024,
      total_bytes: 2.5 * 1024 * 1024,
    };
    expect(backupsText(modpackSyncStatusDto({ backups }))).toBe("2.5 MB · 2 个旧版本");
  });

  it("清除备份依次看写不写得了记录、未完成", () => {
    const pending = modpackSyncStatusDto({ pending: { kind: "rollback", from: null, to: { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null }, created_at: 1 } });
    expect(clearBlockReason({ settingsReason: "正在安装" }, pending)).toBe("正在安装");
    expect(clearBlockReason({ settingsReason: undefined }, pending)).toBe(MODPACK_CARD_COPY.pendingLock);
    expect(clearBlockReason({ settingsReason: undefined }, modpackSyncStatusDto())).toBeUndefined();
  });

  it("跟随级别只能设不跟随与提示；读到自动时补一项只作显示", () => {
    expect(followOptions("prompt").map((o) => [o.value, o.label, o.disabled])).toEqual([
      ["none", "不跟随", undefined],
      ["prompt", "提示", undefined],
    ]);
    expect(followOptions("auto").map((o) => [o.value, o.disabled])).toEqual([
      ["none", undefined],
      ["prompt", undefined],
      ["auto", true],
    ]);
  });

  it("未完成的那次从哪版到哪版：版本号原样交给状态层，不知道为 null", () => {
    const to = { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null };
    expect(pendingVersions({ kind: "update", from: { version_id: "fo-641", version_number: "6.4.1", name: null, published_at: null }, to, created_at: 1 })).toEqual({ pendingFrom: "6.4.1", pendingTo: "6.5.0" });
    expect(pendingVersions({ kind: "update", from: null, to: { ...to, version_number: null }, created_at: 1 })).toEqual({ pendingFrom: null, pendingTo: null });
    expect(unfinishedBody({ kind: "update", from: null, to, created_at: 1 })).toBe("从 版本未知 到 6.5.0 时中断。请继续完成，或回到中断前的版本。");
  });
});

describe("提示条", () => {
  const CURRENT_ID = "fo-641";
  const pending: ModpackSyncStatusDto["pending"] = { kind: "update", from: null, to: { version_id: "fo-650", version_number: "6.5.0", name: null, published_at: null }, created_at: 1 };
  const kinds = (status: ModpackSyncStatusDto, isolated: boolean | null, check: ModpackUpdateCheckDto | undefined) => cardNotices(status, { isolated }, check).map((n) => n.kind);

  it("什么都没有时一条都不出", () => {
    expect(kinds(modpackSyncStatusDto(), true, modpackUpdateCheckDto())).toEqual([]);
  });

  it(`按优先级至多 ${NOTICE_LIMIT} 条：未完成 > 关了隔离 > 撤下 > 发布后被改 > 收起 > 其他线`, () => {
    const all = modpackSyncStatusDto({ pending, modified_versions: [CURRENT_ID], delisted: { kind: "project", version_id: CURRENT_ID, seen_at: 1 } });
    const other = brief({ version_id: "fo-700", version_number: "7.0.0", game_versions: ["1.21.4"] });
    expect(kinds(all, false, modpackUpdateCheckDto({ current_listed: false, other_line: other }))).toEqual(["unfinished", "not_isolated"]);
    expect(kinds(modpackSyncStatusDto({ modified_versions: [CURRENT_ID], delisted: { kind: "project", version_id: CURRENT_ID, seen_at: 1 } }), true, undefined)).toEqual(["taken_down", "content_changed"]);
    expect(kinds(modpackSyncStatusDto({ modified_versions: [CURRENT_ID] }), true, modpackUpdateCheckDto({ current_listed: false, other_line: other }))).toEqual(["content_changed", "unlisted"]);
    expect(kinds(modpackSyncStatusDto(), true, modpackUpdateCheckDto({ current_listed: false, other_line: other }))).toEqual(["unlisted", "other_line"]);
    expect(kinds(modpackSyncStatusDto(), true, modpackUpdateCheckDto({ other_line: other }))).toEqual(["other_line"]);
  });

  it("撤下：检查时当前版本查不到，或下架信号指向整个工程或当前版本；指向别的版本不算", () => {
    expect(kinds(modpackSyncStatusDto(), true, { kind: "current_missing", checked_at_ms: 1, version_id: CURRENT_ID })).toEqual(["taken_down"]);
    expect(kinds(modpackSyncStatusDto({ delisted: { kind: "version", version_id: CURRENT_ID, seen_at: 1 } }), true, undefined)).toEqual(["taken_down"]);
    expect(kinds(modpackSyncStatusDto({ delisted: { kind: "version", version_id: "fo-630", seen_at: 1 } }), true, undefined)).toEqual([]);
    expect(kinds(modpackSyncStatusDto({ delisted: { kind: "unknown", version_id: CURRENT_ID, seen_at: 1 } }), true, undefined)).toEqual([]);
  });

  it("回到上一版后，留着的结果还是换之前那一版的：撤下与恶意都不出，没带版本号的也不出；状态里的信号照认", () => {
    const back = { version_id: "fo-630", version_number: "6.3.0", name: null, published_at: null };
    const missing: ModpackUpdateCheckDto = { kind: "current_missing", checked_at_ms: 1, version_id: CURRENT_ID };
    const malware: ModpackUpdateCheckDto = { kind: "platform_malware", checked_at_ms: 1, version_id: CURRENT_ID };
    const rolledBack = modpackSyncStatusDto({ current: back, delisted: { kind: "version", version_id: CURRENT_ID, seen_at: 1 } });
    expect(kinds(rolledBack, true, missing)).toEqual([]);
    expect(kinds(rolledBack, true, malware)).toEqual([]);
    expect(kinds(modpackSyncStatusDto(), true, { kind: "current_missing", checked_at_ms: 1 })).toEqual([]);
    expect(kinds(modpackSyncStatusDto({ current: null }), true, malware)).toEqual([]);
    // 整个工程没了时换到哪一版都一样；旧的恶意结果不算，也不挡住撤下
    expect(kinds(modpackSyncStatusDto({ current: back, delisted: { kind: "project", version_id: CURRENT_ID, seen_at: 1 } }), true, malware)).toEqual(["taken_down"]);
  });

  it("检出恶意排在未完成之后、隔离与撤下之前", () => {
    const malware: ModpackUpdateCheckDto = { kind: "platform_malware", checked_at_ms: 1, version_id: CURRENT_ID };
    expect(kinds(modpackSyncStatusDto(), false, malware)).toEqual(["platform_malware", "not_isolated"]);
    expect(kinds(modpackSyncStatusDto({ pending }), false, malware)).toEqual(["unfinished", "platform_malware"]);
  });

  it("检出恶意时不再出撤下：两条给的是同一套账户安全建议", () => {
    const delisted = modpackSyncStatusDto({ delisted: { kind: "version", version_id: CURRENT_ID, seen_at: 1 } });
    expect(kinds(delisted, true, { kind: "platform_malware", checked_at_ms: 1, version_id: CURRENT_ID })).toEqual(["platform_malware"]);
  });

  it("放在卡头下的只有检出恶意与撤下", () => {
    const danger = (status: ModpackSyncStatusDto, isolated: boolean, check: ModpackUpdateCheckDto) => cardNotices(status, { isolated }, check).filter(isDangerNotice).map((n) => n.kind);
    expect(danger(modpackSyncStatusDto({ pending }), true, { kind: "platform_malware", checked_at_ms: 1, version_id: CURRENT_ID })).toEqual(["platform_malware"]);
    expect(danger(modpackSyncStatusDto({ modified_versions: [CURRENT_ID] }), true, { kind: "current_missing", checked_at_ms: 1, version_id: CURRENT_ID })).toEqual(["taken_down"]);
    expect(danger(modpackSyncStatusDto({ pending }), false, modpackUpdateCheckDto())).toEqual([]);
  });

  it("发布后被改只看当前版本；隔离读不出时不出提示", () => {
    expect(kinds(modpackSyncStatusDto({ modified_versions: ["fo-650"] }), null, undefined)).toEqual([]);
  });

  it("其他线那条列出经过滤的游戏版本与第一个加载器", () => {
    expect(otherLineText(brief({ game_versions: ["1.21.4", "1.21.5"], loaders: ["quilt", "fabric"] }))).toBe("此整合包有面向 1.21.4、1.21.5 Quilt 的版本");
    expect(otherLineText(brief({ game_versions: ["Microsoft"], loaders: [] }))).toBe(`此整合包有面向 ${MASKED_MICROSOFT} 的版本`);
    expect(otherLineText(brief({ game_versions: [], loaders: ["liteloader"] }))).toBe("此整合包有面向 LiteLoader 的版本");
    expect(() => otherLineText(brief({ game_versions: [], loaders: [] }))).toThrow();
  });
});

describe("头图警示标签", () => {
  const CURRENT_ID = "fo-641";
  const malware: ModpackUpdateCheckDto = { kind: "platform_malware", checked_at_ms: 1, version_id: CURRENT_ID };
  const delisted = (kind: "project" | "version", versionId: string) => modpackSyncStatusDto({ delisted: { kind, version_id: versionId, seen_at: 1 } });

  it("撤下凭检查时查不到当前版本或状态里记着的信号认，没有检查结果也算；恶意优先于撤下", () => {
    expect(packAlert(modpackSyncStatusDto(), modpackUpdateCheckDto())).toBeNull();
    expect(packAlert(modpackSyncStatusDto(), { kind: "current_missing", checked_at_ms: 1, version_id: CURRENT_ID })).toBe("taken_down");
    expect(packAlert(delisted("version", CURRENT_ID), undefined)).toBe("taken_down");
    expect(packAlert(delisted("project", CURRENT_ID), undefined)).toBe("taken_down");
    expect(packAlert(delisted("version", CURRENT_ID), malware)).toBe("malware");
  });

  it("换了版本、检查结果还是换之前那一版的：撤下与恶意都不算到现在这一版头上", () => {
    expect(packAlert(delisted("version", "fo-630"), { kind: "current_missing", checked_at_ms: 1, version_id: "fo-630" })).toBeNull();
    expect(packAlert(modpackSyncStatusDto(), { kind: "current_missing", checked_at_ms: 1 })).toBeNull();
    expect(packAlert(modpackSyncStatusDto(), { ...malware, version_id: "fo-630" })).toBeNull();
  });
});
