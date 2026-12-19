import { describe, expect, it } from "vitest";
import type { ChannelHeadDto, ChannelHeadState, ChannelRelation, RefusalReason, RefusedUpdateDto, SwitchJudgmentDto, SwitchState, UpdateChannel } from "../../ipc/system";
import type { UpdaterInfoDto } from "../queries/catalog";
import {
  canCheck,
  downloadFraction,
  hasPanel,
  INITIAL_UPDATER_STATE,
  isSwitchPhase,
  showsUpdateDot,
  supportedChannels,
  updaterReducer,
  type DownloadRefusal,
  type SwitchReturn,
  type UpdateInfo,
  type UpdaterChannels,
  type UpdaterEvent,
  type UpdaterPhase,
  type UpdaterState,
} from "./machine";

const UPDATE: UpdateInfo = { version: "0.2.1", current_version: "0.2.0", notes: "修复若干问题", date: Date.UTC(2026, 9, 28), channel: "stable", switch: false };

/** info() 默认值折出的通道信息。 */
const STABLE_SAME: UpdaterChannels = { package_channel: "stable", preference: "stable", relation: "same", channel_heads: [], refused: [], switch: null };

function info(overrides: Partial<UpdaterInfoDto> = {}): UpdaterInfoDto {
  return {
    current_version: "0.2.0",
    supported: true,
    unsupported_reason: null,
    package_channel: "stable",
    preference: "stable",
    relation: "same",
    available: null,
    channel_heads: [],
    refused: [],
    downloaded_version: null,
    downloaded_channel: null,
    downloaded_intent: null,
    install_on_exit: false,
    switch: null,
    ...overrides,
  };
}

function at(phase: UpdaterPhase, extra: Partial<UpdaterState> = {}): UpdaterState {
  return { ...INITIAL_UPDATER_STATE, currentVersion: "0.2.0", phase, ...extra };
}

function run(state: UpdaterState, ...events: UpdaterEvent[]): UpdaterState {
  return events.reduce(updaterReducer, state);
}

describe("后端信息同步进状态机", () => {
  it("不支持更新的环境一律为 unsupported，并带出原因", () => {
    const next = run(INITIAL_UPDATER_STATE, { type: "info", info: info({ supported: false, unsupported_reason: "debug_build", available: UPDATE }) });
    expect(next.phase).toEqual({ kind: "unsupported", reason: "debug_build" });
    expect(next.currentVersion).toBe("0.2.0");
    const unsigned = run(INITIAL_UPDATER_STATE, { type: "info", info: info({ supported: false, unsupported_reason: "signed_version_not_required", available: UPDATE }) });
    expect(unsigned.phase).toEqual({ kind: "unsupported", reason: "signed_version_not_required" });
  });

  it("已下载的版本优先于检查结果；退出时安装为真时进入 install_on_exit", () => {
    const downloaded = { downloaded_version: "0.2.1", downloaded_channel: "stable", downloaded_intent: "update" } as const;
    expect(run(INITIAL_UPDATER_STATE, { type: "info", info: info({ available: UPDATE, ...downloaded }) }).phase).toEqual({ kind: "ready", update: UPDATE });
    expect(run(INITIAL_UPDATER_STATE, { type: "info", info: info({ available: UPDATE, ...downloaded, install_on_exit: true }) }).phase).toEqual({
      kind: "install_on_exit",
      update: UPDATE,
    });
  });

  it("已下载的版本与检查结果不是同一版时按版本号补出更新信息，不借用另一版的说明", () => {
    const next = run(INITIAL_UPDATER_STATE, { type: "info", info: info({ available: { ...UPDATE, version: "0.2.2" }, downloaded_version: "0.2.1", downloaded_channel: "stable", downloaded_intent: "update" }) });
    expect(next.phase).toEqual({ kind: "ready", update: { version: "0.2.1", current_version: "0.2.0", notes: null, date: null, channel: "stable", switch: false } });
  });

  it("检查中、下载中、安装中不被后端信息覆盖", () => {
    const downloading: UpdaterPhase = { kind: "downloading", update: UPDATE, taskId: "t1", bytes: 10, totalBytes: 100, source: { index: 1, count: 4, name: "hk" } };
    for (const phase of [{ kind: "checking" } as const, downloading, { kind: "installing", update: UPDATE } as const]) {
      expect(run(at(phase), { type: "info", info: info({ available: UPDATE }) }).phase).toEqual(phase);
    }
  });

  it("后端没有可报的更新时，会话内的「已是最新」「检查失败」保留；带版本的阶段回到 idle", () => {
    expect(run(at({ kind: "up_to_date", checkedAt: 5 }), { type: "info", info: info() }).phase).toEqual({ kind: "up_to_date", checkedAt: 5 });
    expect(run(at({ kind: "check_failed", message: "超时", network: "timeout", staleChannel: null }), { type: "info", info: info() }).phase).toEqual({ kind: "check_failed", message: "超时", network: "timeout", staleChannel: null });
    expect(run(at({ kind: "ready", update: UPDATE }), { type: "info", info: info({ current_version: "0.2.1" }) })).toEqual(
      at({ kind: "idle" }, { currentVersion: "0.2.1", channels: STABLE_SAME }),
    );
  });

  it("同一版本下载失败后再同步，失败原因保留，重试入口不丢", () => {
    const failed: UpdaterPhase = { kind: "download_failed", update: UPDATE, reason: "连接被重置", signature: false, network: "connect", sourcesTried: 3, refusal: null };
    expect(run(at(failed), { type: "info", info: info({ available: UPDATE }) }).phase).toEqual(failed);
    expect(run(at(failed), { type: "info", info: info({ available: { ...UPDATE, version: "0.3.0" } }) }).phase).toEqual({
      kind: "available",
      update: { ...UPDATE, version: "0.3.0" },
    });
  });
});

describe("检查", () => {
  it("idle -> checking -> up_to_date 记下检查时刻；有更新时进入 available", () => {
    expect(run(at({ kind: "idle" }), { type: "check_start" }, { type: "check_done", update: null, at: 1234 }).phase).toEqual({ kind: "up_to_date", checkedAt: 1234 });
    expect(run(at({ kind: "idle" }), { type: "check_start" }, { type: "check_done", update: UPDATE, at: 1 }).phase).toEqual({ kind: "available", update: UPDATE });
  });

  it("失败进入 check_failed，重试再回到 checking", () => {
    const failed = run(at({ kind: "idle" }), { type: "check_start" }, { type: "check_failed", message: "DNS 解析失败", network: "connect", staleChannel: null });
    expect(failed.phase).toEqual({ kind: "check_failed", message: "DNS 解析失败", network: "connect", staleChannel: null });
    expect(run(failed, { type: "check_start" }).phase).toEqual({ kind: "checking" });
  });

  it("不支持、下载中、已下载、安装中都不能检查", () => {
    const blocked: UpdaterPhase[] = [
      { kind: "unsupported", reason: "missing_pubkey" },
      { kind: "downloading", update: UPDATE, taskId: "t", bytes: 0, totalBytes: null, source: null },
      { kind: "ready", update: UPDATE },
      { kind: "install_on_exit", update: UPDATE },
      { kind: "installing", update: UPDATE },
      { kind: "checking" },
    ];
    for (const phase of blocked) {
      expect(canCheck(phase)).toBe(false);
      expect(run(at(phase), { type: "check_start" }).phase).toBe(phase);
    }
    expect(canCheck({ kind: "available", update: UPDATE })).toBe(true);
  });

  it("不在检查中时到达的检查结果被丢弃", () => {
    const state = at({ kind: "ready", update: UPDATE });
    expect(run(state, { type: "check_done", update: null, at: 9 })).toBe(state);
    expect(run(state, { type: "check_failed", message: "x", network: null, staleChannel: null })).toBe(state);
  });
});

describe("下载", () => {
  const start = run(at({ kind: "available", update: UPDATE }), { type: "download_start", taskId: "t1" });

  it("从 available 开始，进度按任务号更新，别的任务的进度被忽略", () => {
    expect(start.phase).toEqual({ kind: "downloading", update: UPDATE, taskId: "t1", bytes: 0, totalBytes: null, source: null });
    const progressed = run(start, { type: "download_progress", taskId: "t1", bytes: 512, totalBytes: 2048 });
    expect(progressed.phase).toMatchObject({ bytes: 512, totalBytes: 2048 });
    expect(run(progressed, { type: "download_progress", taskId: "stale", bytes: 9999, totalBytes: 9999 })).toBe(progressed);
  });

  it("完成进入 ready；失败带原因与是否签名问题；取消回到 available", () => {
    expect(run(start, { type: "download_done", taskId: "t1", update: UPDATE }).phase).toEqual({ kind: "ready", update: UPDATE });
    expect(run(start, { type: "download_failed", taskId: "t1", reason: "签名不符", signature: true, network: null, sourcesTried: 1, refusal: null }).phase).toEqual({
      kind: "download_failed",
      update: UPDATE,
      reason: "签名不符",
      signature: true,
      network: null,
      sourcesTried: 1,
      refusal: null,
    });
    expect(run(start, { type: "download_failed", taskId: "t1", reason: "error sending request", signature: false, network: "timeout", sourcesTried: 4, refusal: null }).phase).toMatchObject({
      reason: "error sending request",
      network: "timeout",
      sourcesTried: 4,
    });
    expect(run(start, { type: "download_cancelled", taskId: "t1" }).phase).toEqual({ kind: "available", update: UPDATE });
  });

  it("下载失败后可以重试；没有可下的版本时不开始", () => {
    const failed = run(start, { type: "download_failed", taskId: "t1", reason: "断网", signature: false, network: "connect", sourcesTried: 2, refusal: null });
    expect(run(failed, { type: "download_start", taskId: "t2" }).phase).toEqual({ kind: "downloading", update: UPDATE, taskId: "t2", bytes: 0, totalBytes: null, source: null });
    const idle = at({ kind: "idle" });
    expect(run(idle, { type: "download_start", taskId: "t3" })).toBe(idle);
  });

  it("换源：记下第几个源，已下的字节归 0、总量回到未知，新源的进度从头接着写", () => {
    const progressed = run(start, { type: "download_source", taskId: "t1", index: 0, count: 4, name: "cn" }, { type: "download_progress", taskId: "t1", bytes: 7_340_032, totalBytes: 22_846_361 });
    expect(progressed.phase).toEqual({ kind: "downloading", update: UPDATE, taskId: "t1", bytes: 7_340_032, totalBytes: 22_846_361, source: { index: 0, count: 4, name: "cn" } });
    const switched = run(progressed, { type: "download_source", taskId: "t1", index: 2, count: 4, name: "global" });
    expect(switched.phase).toEqual({ kind: "downloading", update: UPDATE, taskId: "t1", bytes: 0, totalBytes: null, source: { index: 2, count: 4, name: "global" } });
    expect(run(switched, { type: "download_progress", taskId: "t1", bytes: 1024, totalBytes: 22_846_361 }).phase).toMatchObject({ bytes: 1024, totalBytes: 22_846_361, source: { index: 2 } });
  });

  it("别的任务或不在下载中时到达的换源事件被丢弃", () => {
    const progressed = run(start, { type: "download_progress", taskId: "t1", bytes: 512, totalBytes: 2048 });
    expect(run(progressed, { type: "download_source", taskId: "stale", index: 1, count: 2, name: "hk" })).toBe(progressed);
    const ready = at({ kind: "ready", update: UPDATE });
    expect(run(ready, { type: "download_source", taskId: "t1", index: 1, count: 2, name: "hk" })).toBe(ready);
  });

  it("downloadFraction：总量未知或为 0 时为 null，并夹在 0 到 1", () => {
    expect(downloadFraction(5, null)).toBeNull();
    expect(downloadFraction(5, 0)).toBeNull();
    expect(downloadFraction(25, 100)).toBe(0.25);
    expect(downloadFraction(150, 100)).toBe(1);
  });
});

describe("安装", () => {
  it("ready 与 install_on_exit 之间互切；安装失败回到 ready", () => {
    const ready = at({ kind: "ready", update: UPDATE });
    const onExit = run(ready, { type: "install_on_exit", enabled: true });
    expect(onExit.phase).toEqual({ kind: "install_on_exit", update: UPDATE });
    expect(run(onExit, { type: "install_on_exit", enabled: false }).phase).toEqual({ kind: "ready", update: UPDATE });
    const installing = run(onExit, { type: "install_start" });
    expect(installing.phase).toEqual({ kind: "installing", update: UPDATE });
    expect(run(installing, { type: "install_failed" }).phase).toEqual({ kind: "ready", update: UPDATE });
  });

  it("安装命令返回（没有随进程退出）：回到 idle，等后端信息给出新版本", () => {
    const installing = at({ kind: "installing", update: UPDATE });
    const done = run(installing, { type: "install_done" }, { type: "info", info: info({ current_version: "0.2.1" }) });
    expect(done).toEqual(at({ kind: "idle" }, { currentVersion: "0.2.1", channels: STABLE_SAME }));
    const ready = at({ kind: "ready", update: UPDATE });
    expect(run(ready, { type: "install_done" })).toBe(ready);
  });

  it("还没下载好时不能安装，也不能设为退出时安装", () => {
    const available = at({ kind: "available", update: UPDATE });
    expect(run(available, { type: "install_start" })).toBe(available);
    expect(run(available, { type: "install_on_exit", enabled: true })).toBe(available);
  });
});

describe("提示点", () => {
  it("没看过、没跳过的新版本亮；打开过面板或跳过后不亮；已下好时一直亮到安装", () => {
    const available = at({ kind: "available", update: UPDATE });
    expect(showsUpdateDot(available, null)).toBe(true);
    expect(showsUpdateDot(available, "0.2.1")).toBe(false);
    const seen = run(available, { type: "panel_seen", version: "0.2.1" });
    expect(showsUpdateDot(seen, null)).toBe(false);
    expect(showsUpdateDot(at({ kind: "ready", update: UPDATE }, { seenVersion: "0.2.1" }), "0.2.1")).toBe(true);
    expect(showsUpdateDot(at({ kind: "install_on_exit", update: UPDATE }, { seenVersion: "0.2.1" }), null)).toBe(true);
    expect(showsUpdateDot(at({ kind: "up_to_date", checkedAt: 1 }), null)).toBe(false);
  });

  it("只有带版本的阶段能打开更新面板", () => {
    expect(hasPanel({ kind: "idle" })).toBe(false);
    expect(hasPanel({ kind: "check_failed", message: "x", network: null, staleChannel: null })).toBe(false);
    expect(hasPanel({ kind: "available", update: UPDATE })).toBe(true);
    expect(hasPanel({ kind: "installing", update: UPDATE })).toBe(true);
  });
});

/** 固定种子的伪随机数（mulberry32）：每次跑出同一组数据，失败可以复现。 */
function seeded(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function pick<T>(rand: () => number, items: readonly T[]): T {
  return items[Math.floor(rand() * items.length)];
}

const CHANNELS: readonly UpdateChannel[] = ["dev", "beta", "stable"];
const RELATIONS: readonly ChannelRelation[] = ["same", "waiting", "following"];
const HEAD_STATES: readonly ChannelHeadState[] = ["published", "not_published", "stale", "failed"];
const REASONS: readonly RefusalReason[] = ["data_too_new", "preference_unsaved"];
const SWITCH_STATES: readonly SwitchState[] = ["unknown", "ready", "not_published", "below_floor", "caught_up", "data_too_new", "target_unsupported", "check_failed"];

describe("通道信息", () => {
  it("信息到达之前为 null；到达后是更新信息里的包的通道、偏好、关系、各通道结果与被拒列表", () => {
    expect(INITIAL_UPDATER_STATE.channels).toBeNull();
    const heads: ChannelHeadDto[] = [
      { channel: "beta", state: "published", version: "1.0.0-beta.3", date: Date.UTC(2026, 10, 2) },
      { channel: "stable", state: "not_published", version: null, date: null },
    ];
    const refused: RefusedUpdateDto[] = [{ version: "1.0.0-beta.2", channel: "beta", reason: "data_too_new", intent: "update" }];
    const next = run(INITIAL_UPDATER_STATE, {
      type: "info",
      info: info({ current_version: "1.0.0-dev.9", package_channel: "dev", preference: "beta", relation: "waiting", channel_heads: heads, refused }),
    });
    expect(next.channels).toEqual({ package_channel: "dev", preference: "beta", relation: "waiting", channel_heads: heads, refused, switch: null });
    expect(next.currentVersion).toBe("1.0.0-dev.9");
  });

  it("每次信息到达整份换成新的，不与上一份合并（固定种子的随机序列，含三项都为空、列表都为空的边界）", () => {
    const rand = seeded(20261110);
    let state = INITIAL_UPDATER_STATE;
    for (let i = 0; i < 40; i++) {
      const unknown = i === 0 || i === 39;
      const heads: ChannelHeadDto[] =
        i === 1
          ? []
          : CHANNELS.filter(() => rand() < 0.7).map((channel) => {
              const headState = pick(rand, HEAD_STATES);
              const listed = headState === "published" || headState === "stale";
              return { channel, state: headState, version: listed ? `1.${i}.0-${channel}.${Math.floor(rand() * 100)}` : null, date: listed ? Math.floor(rand() * 2 ** 40) : null };
            });
      const refused: RefusedUpdateDto[] = rand() < 0.4 ? [] : [{ version: `1.${i}.0`, channel: pick(rand, CHANNELS), reason: pick(rand, REASONS), intent: "update" }];
      const judged = !unknown && rand() < 0.5;
      const fields: UpdaterChannels = {
        package_channel: unknown ? null : pick(rand, CHANNELS),
        preference: unknown ? null : pick(rand, CHANNELS),
        relation: unknown ? null : pick(rand, RELATIONS),
        channel_heads: heads,
        refused,
        switch: judged ? { target_channel: pick(rand, CHANNELS), state: pick(rand, SWITCH_STATES), version: rand() < 0.5 ? null : `1.${i}.0-beta.${i}`, date: rand() < 0.5 ? null : i } : null,
      };
      const prev = state.channels;
      state = run(state, { type: "info", info: info(fields) });
      expect(state.channels).toEqual(fields);
      expect(state.channels).not.toBe(prev);
    }
  });

  it("包的通道认不出：三项都为 null，阶段是不支持", () => {
    const next = run(INITIAL_UPDATER_STATE, {
      type: "info",
      info: info({ current_version: "0.0.0-local", supported: false, unsupported_reason: "unknown_channel", package_channel: null, preference: null, relation: null }),
    });
    expect(next.phase).toEqual({ kind: "unsupported", reason: "unknown_channel" });
    expect(next.channels).toEqual({ package_channel: null, preference: null, relation: null, channel_heads: [], refused: [], switch: null });
  });

  it("下载进度只换阶段，通道信息仍是同一个对象：只取通道信息的订阅方不跟着进度重渲染", () => {
    const synced = run(at({ kind: "idle" }), { type: "info", info: info({ available: UPDATE }) });
    const progressed = run(synced, { type: "download_start", taskId: "t1" }, { type: "download_progress", taskId: "t1", bytes: 10, totalBytes: 100 });
    expect(progressed.phase).toMatchObject({ kind: "downloading", bytes: 10 });
    expect(progressed.channels).toBe(synced.channels);
  });
});

describe("后端信息折成阶段：通道与被拒", () => {
  it("别的通道的候选照样进入 available，通道取自候选", () => {
    const candidate: UpdateInfo = { version: "1.1.0-beta.1", current_version: "1.1.0-dev.4", notes: null, date: null, channel: "beta", switch: false };
    const next = run(INITIAL_UPDATER_STATE, { type: "info", info: info({ current_version: "1.1.0-dev.4", package_channel: "dev", preference: "dev", available: candidate }) });
    expect(next.phase).toEqual({ kind: "available", update: candidate });
  });

  it("已下好的包：通道只认 downloaded_channel，同一版的检查结果只借说明与发布时间", () => {
    const listed: UpdateInfo = { version: "1.1.0-beta.1", current_version: "1.0.0", notes: "主页加了资讯", date: 1_700_000_000_000, channel: "stable", switch: false };
    const base = { current_version: "1.0.0", available: listed, downloaded_version: "1.1.0-beta.1", downloaded_channel: "beta", downloaded_intent: "update" } as const;
    expect(run(INITIAL_UPDATER_STATE, { type: "info", info: info(base) }).phase).toEqual({
      kind: "ready",
      update: { version: "1.1.0-beta.1", current_version: "1.0.0", notes: "主页加了资讯", date: 1_700_000_000_000, channel: "beta", switch: false },
    });
    expect(run(INITIAL_UPDATER_STATE, { type: "info", info: info({ ...base, install_on_exit: true }) }).phase).toEqual({
      kind: "install_on_exit",
      update: { version: "1.1.0-beta.1", current_version: "1.0.0", notes: "主页加了资讯", date: 1_700_000_000_000, channel: "beta", switch: false },
    });
  });

  it("后端报了已下好的包却没报通道或用意，或切换包又报了退出时安装：是违约，直接抛出", () => {
    const downloaded = { downloaded_version: "0.2.1", downloaded_channel: "stable", downloaded_intent: "update" } as const;
    expect(() => run(INITIAL_UPDATER_STATE, { type: "info", info: info({ ...downloaded, downloaded_channel: null }) })).toThrow("却没报它所属的通道");
    expect(() => run(INITIAL_UPDATER_STATE, { type: "info", info: info({ ...downloaded, downloaded_intent: null }) })).toThrow("用意却是 null");
    expect(() => run(INITIAL_UPDATER_STATE, { type: "info", info: info({ ...downloaded, downloaded_intent: "switch", install_on_exit: true }) })).toThrow("却又报了退出时安装");
  });

  it("被拒装的下载失败：后端不再报那一版时仍保留；同一版仍在时同样保留；出现别的新版本时让位", () => {
    const refused: UpdaterPhase = { kind: "download_failed", update: UPDATE, reason: "0.2.1 无法读取本机数据", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" };
    const entry: RefusedUpdateDto = { version: "0.2.1", channel: "stable", reason: "data_too_new", intent: "update" };
    const gone = run(at(refused), { type: "info", info: info({ refused: [entry] }) });
    expect(gone.phase).toEqual(refused);
    expect(gone.channels?.refused).toEqual([entry]);
    expect(run(at(refused), { type: "info", info: info({ available: UPDATE, refused: [entry] }) }).phase).toEqual(refused);
    const newer: UpdateInfo = { ...UPDATE, version: "0.2.2" };
    expect(run(at(refused), { type: "info", info: info({ available: newer, refused: [entry] }) }).phase).toEqual({ kind: "available", update: newer });
    // 不是被拒的下载失败照旧：那一版不在了就回到 idle
    expect(run(at({ ...refused, refusal: null }), { type: "info", info: info() }).phase).toEqual({ kind: "idle" });
  });
});

describe("改更新通道", () => {
  const changed = info({ package_channel: "stable", preference: "beta", relation: "following", channel_heads: [], refused: [] });
  const BETA_FOLLOWING: UpdaterChannels = { package_channel: "stable", preference: "beta", relation: "following", channel_heads: [], refused: [], switch: null };
  const downloading: UpdaterPhase = { kind: "downloading", update: UPDATE, taskId: "t1", bytes: 10, totalBytes: 100, source: null };
  const resets: UpdaterPhase[] = [
    { kind: "idle" },
    { kind: "up_to_date", checkedAt: 5 },
    { kind: "check_failed", message: "测试版的更新源尚未同步", network: null, staleChannel: "beta" },
    { kind: "available", update: UPDATE },
    { kind: "download_failed", update: UPDATE, reason: "连接被重置", signature: false, network: "connect", sourcesTried: 2, refusal: null },
    { kind: "download_failed", update: UPDATE, reason: "读不了", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" },
    { kind: "ready", update: UPDATE },
    { kind: "install_on_exit", update: UPDATE },
  ];
  // 代次取随机值，含最小的 1 与最大的安全整数
  const rand = seeded(42);
  const generations = [1, Number.MAX_SAFE_INTEGER, ...Array.from({ length: resets.length }, () => 2 + Math.floor(rand() * 1_000_000))];

  it("idle、up_to_date、check_failed、available、download_failed、ready、install_on_exit 都回到 idle，通道信息换成写完之后的，欠下一次检查", () => {
    resets.forEach((phase, i) => {
      const generation = generations[i];
      const next = run(at(phase, { channels: STABLE_SAME }), { type: "preference_changed", info: changed, generation });
      expect(next.phase).toEqual({ kind: "idle" });
      expect(next.channels).toEqual(BETA_FOLLOWING);
      expect(next.channelCheckDue).toBe(generation);
    });
  });

  it("检查中、下载中、安装中阶段不动，通道信息照样换、检查照样欠下", () => {
    for (const phase of [{ kind: "checking" } as const, downloading, { kind: "installing", update: UPDATE } as const]) {
      const next = run(at(phase), { type: "preference_changed", info: changed, generation: 7 });
      expect(next.phase).toEqual(phase);
      expect(next.channels).toEqual(BETA_FOLLOWING);
      expect(next.channelCheckDue).toBe(7);
    }
  });

  it("写完之后的信息说不支持：阶段跟着变成不支持", () => {
    const next = run(at({ kind: "available", update: UPDATE }), { type: "preference_changed", info: { ...changed, supported: false, unsupported_reason: "pubkey_mismatch" }, generation: 3 });
    expect(next.phase).toEqual({ kind: "unsupported", reason: "pubkey_mismatch" });
  });

  it("欠着的检查在下一次检查开始时清掉；被拒的检查开始不清", () => {
    const due = run(at({ kind: "up_to_date", checkedAt: 1 }), { type: "preference_changed", info: changed, generation: 4 });
    expect(run(due, { type: "check_start" })).toEqual({ ...due, phase: { kind: "checking" }, channelCheckDue: null });
    const blocked = { ...due, phase: downloading };
    expect(run(blocked, { type: "check_start" })).toBe(blocked);
    // 连着改几次，号只换成最后那次的
    expect(run(due, { type: "preference_changed", info: changed, generation: 5 }, { type: "preference_changed", info: changed, generation: 6 }).channelCheckDue).toBe(6);
  });
});

describe("检查作废与更新源没跟上", () => {
  it("检查作废只在检查中生效，回到 idle、不落失败；别的阶段原样返回", () => {
    const checking = at({ kind: "checking" });
    expect(run(checking, { type: "check_superseded" })).toEqual(at({ kind: "idle" }));
    const others: UpdaterPhase[] = [{ kind: "idle" }, { kind: "up_to_date", checkedAt: 3 }, { kind: "available", update: UPDATE }, { kind: "ready", update: UPDATE }];
    for (const phase of others) {
      const state = at(phase);
      expect(run(state, { type: "check_superseded" })).toBe(state);
    }
  });

  it("检查失败带上更新源没跟上的那个通道；之后照常能重试", () => {
    const failed = run(at({ kind: "idle" }), { type: "check_start" }, { type: "check_failed", message: "测试版的更新源给出的版本旧", network: null, staleChannel: "beta" });
    expect(failed.phase).toEqual({ kind: "check_failed", message: "测试版的更新源给出的版本旧", network: null, staleChannel: "beta" });
    expect(run(failed, { type: "check_start" }).phase).toEqual({ kind: "checking" });
  });
});

describe("下载被拒", () => {
  const start = run(at({ kind: "available", update: UPDATE }), { type: "download_start", taskId: "t1" });
  const refused = run(start, { type: "download_failed", taskId: "t1", reason: "0.2.1 无法读取本机数据", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" });

  it("落进带 refusal 的下载失败，被拒的版本与通道就是阶段里的那一版", () => {
    expect(refused.phase).toEqual({ kind: "download_failed", update: UPDATE, reason: "0.2.1 无法读取本机数据", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" });
  });

  it("不能从被拒的下载失败重新开始下载，但能检查更新", () => {
    expect(run(refused, { type: "download_start", taskId: "t2" })).toBe(refused);
    expect(canCheck(refused.phase)).toBe(true);
    expect(run(refused, { type: "check_start" }).phase).toEqual({ kind: "checking" });
  });
});

describe("支持自更新时的通道三项", () => {
  // 各通道的结果与被拒的版本不进返回值：给非空的，确认只取三项
  const HEADS: ChannelHeadDto[] = [{ channel: "beta", state: "published", version: "1.1.0-beta.2", date: null }];
  const REFUSED: RefusedUpdateDto[] = [{ version: "1.1.0-beta.1", channel: "beta", reason: "data_too_new", intent: "update" }];

  it("三项都有时原样交回，通道的每种组合与每种关系都一样", () => {
    for (const packageChannel of CHANNELS) {
      for (const preference of CHANNELS) {
        for (const relation of RELATIONS) {
          expect(supportedChannels({ package_channel: packageChannel, preference, relation, channel_heads: HEADS, refused: REFUSED, switch: null })).toEqual({ packageChannel, preference, relation });
        }
      }
    }
  });

  it("缺任一项都是后端违约：报错写出三项的实际值，不猜成哪条线", () => {
    const channelOrNull: readonly (UpdateChannel | null)[] = [null, ...CHANNELS];
    const relationOrNull: readonly (ChannelRelation | null)[] = [null, ...RELATIONS];
    let broken = 0;
    for (const packageChannel of channelOrNull) {
      for (const preference of channelOrNull) {
        for (const relation of relationOrNull) {
          if (packageChannel !== null && preference !== null && relation !== null) continue;
          broken += 1;
          expect(() => supportedChannels({ package_channel: packageChannel, preference, relation, channel_heads: [], refused: [], switch: null })).toThrow(
            `支持自更新时 updater_info 应给出包的通道、偏好与关系，实为 ${JSON.stringify([packageChannel, preference, relation])}`,
          );
        }
      }
    }
    // 4 × 4 × 4 种取值里去掉三项全有的 27 种，只缺关系（包的通道与偏好都在）的 9 种也在其中
    expect(broken).toBe(37);
  });
});

describe("立即切换", () => {
  /** 预览版 1.0.0-dev.60 等测试版。 */
  const WAITING = { current_version: "1.0.0-dev.60", package_channel: "dev", preference: "beta", relation: "waiting" } as const;
  const TARGET: UpdateInfo = { version: "1.0.0-beta.4", current_version: "1.0.0-dev.60", notes: "测试版的说明", date: 1_700_000_000_000, channel: "beta", switch: true };
  const READY: SwitchJudgmentDto = { target_channel: "beta", state: "ready", version: "1.0.0-beta.4", date: 1_700_000_000_000 };
  const NEWER: UpdateInfo = { version: "1.0.0", current_version: "1.0.0-dev.60", notes: "正式版发布", date: null, channel: "stable", switch: false };
  const UP_TO_DATE: SwitchReturn = { kind: "up_to_date", checkedAt: 77 };
  const RETURNS: readonly SwitchReturn[] = [{ kind: "idle" }, UP_TO_DATE, { kind: "check_failed", message: "超时", network: "timeout", staleChannel: null }];

  /** 等待中、信息已同步、停在 returnTo 的状态。 */
  function waitingAt(returnTo: SwitchReturn): UpdaterState {
    return run({ ...INITIAL_UPDATER_STATE, phase: returnTo }, { type: "info", info: info(WAITING) });
  }

  /** 从 returnTo 点「切换到…」并判定为 ready：带 switch 的 available。 */
  function offered(returnTo: SwitchReturn = UP_TO_DATE): UpdaterState {
    return run(waitingAt(returnTo), { type: "check_start" }, { type: "switch_ready", update: TARGET, judgment: READY, returnTo });
  }

  const failedSwitch = (refusal: DownloadRefusal | null): UpdaterEvent => ({
    type: "download_failed",
    taskId: "s1",
    reason: "原文",
    signature: false,
    network: null,
    sourcesTried: 1,
    refusal,
  });

  it("判定为 ready：进入带 switch 的 available，候选就是给的那一版，记下来处，判定替换进通道信息", () => {
    for (const returnTo of RETURNS) {
      const state = offered(returnTo);
      expect(state.phase).toEqual({ kind: "available", update: TARGET });
      expect(state.phase.kind === "available" && state.phase.update).toBe(TARGET);
      expect(state.switchReturn).toBe(returnTo);
      expect(state.channels?.switch).toBe(READY);
      expect(state.channels?.preference).toBe("beta");
      expect(isSwitchPhase(state.phase)).toBe(true);
    }
  });

  it("判定不是 ready 或判定前被拒：回到来处，有判定时替换进通道信息，没有时通道信息不动", () => {
    for (const returnTo of RETURNS) {
      const checking = run(waitingAt(returnTo), { type: "check_start" });
      const judgment: SwitchJudgmentDto = { target_channel: "beta", state: "below_floor", version: "1.0.0-beta.2", date: null };
      const judged = run(checking, { type: "switch_judged", judgment, returnTo });
      expect(judged.phase).toBe(returnTo);
      expect(judged.channels?.switch).toBe(judgment);
      expect(judged.switchReturn).toBeNull();
      const refused = run(checking, { type: "switch_judged", judgment: null, returnTo });
      expect(refused.phase).toBe(returnTo);
      expect(refused.channels).toBe(checking.channels);
    }
  });

  it("两种判定事件只在检查中生效", () => {
    for (const phase of [{ kind: "idle" } as const, UP_TO_DATE, { kind: "available", update: NEWER } as const, { kind: "ready", update: TARGET } as const]) {
      const state = run(at(phase), { type: "info", info: info(WAITING) });
      expect(run(state, { type: "switch_ready", update: TARGET, judgment: READY, returnTo: UP_TO_DATE })).toBe(state);
      expect(run(state, { type: "switch_judged", judgment: READY, returnTo: UP_TO_DATE })).toBe(state);
    }
  });

  it("放弃：从带 switch 的 available、download_failed 回到来处，up_to_date 的检查时间照旧；别的阶段原样返回", () => {
    const available = offered();
    const back = run(available, { type: "switch_abandoned" });
    expect(back.phase).toEqual({ kind: "up_to_date", checkedAt: 77 });
    expect(back.switchReturn).toBeNull();
    const failed = run(available, { type: "download_start", taskId: "s1" }, failedSwitch(null));
    expect(failed.switchReturn).toBe(UP_TO_DATE);
    expect(run(failed, { type: "switch_abandoned" }).phase).toBe(UP_TO_DATE);
    const refused = run(available, { type: "download_start", taskId: "s1" }, failedSwitch("target_changed"));
    expect(run(refused, { type: "switch_abandoned" }).phase).toBe(UP_TO_DATE);
    for (const phase of [{ kind: "available", update: NEWER } as const, { kind: "ready", update: TARGET } as const, { kind: "idle" } as const]) {
      const state = at(phase);
      expect(run(state, { type: "switch_abandoned" })).toBe(state);
    }
    const downloading = run(available, { type: "download_start", taskId: "s1" });
    expect(run(downloading, { type: "switch_abandoned" })).toBe(downloading);
  });

  it("下载走与普通更新同一套阶段：来处一路带着，取消回到带 switch 的 available，下好进 ready 后来处清掉", () => {
    const downloading = run(offered(), { type: "download_start", taskId: "s1" }, { type: "download_progress", taskId: "s1", bytes: 10, totalBytes: 100 });
    expect(downloading.phase).toMatchObject({ kind: "downloading", update: TARGET, bytes: 10 });
    expect(downloading.switchReturn).toBe(UP_TO_DATE);
    const cancelled = run(downloading, { type: "download_cancelled", taskId: "s1" });
    expect(cancelled.phase).toEqual({ kind: "available", update: TARGET });
    expect(cancelled.switchReturn).toBe(UP_TO_DATE);
    const ready = run(downloading, { type: "download_done", taskId: "s1", update: TARGET });
    expect(ready.phase).toEqual({ kind: "ready", update: TARGET });
    expect(ready.switchReturn).toBeNull();
  });

  it("带 switch 的 available 不能检查；带 switch 的 download_failed 能，检查开始时来处清掉", () => {
    const available = offered();
    expect(canCheck(available.phase)).toBe(false);
    expect(run(available, { type: "check_start" })).toBe(available);
    for (const refusal of [null, "data_too_new", "target_unsupported", "below_floor", "target_changed"] as const) {
      const failed = run(available, { type: "download_start", taskId: "s1" }, failedSwitch(refusal));
      expect(canCheck(failed.phase)).toBe(true);
      const checking = run(failed, { type: "check_start" });
      expect(checking.phase).toEqual({ kind: "checking" });
      expect(checking.switchReturn).toBeNull();
    }
  });

  it("拒绝类的切换下载失败不能重新开始；能重试的可以，版本不变", () => {
    const available = offered();
    for (const refusal of ["data_too_new", "target_unsupported", "below_floor", "target_changed"] as const) {
      const refused = run(available, { type: "download_start", taskId: "s1" }, failedSwitch(refusal));
      expect(refused.phase).toMatchObject({ kind: "download_failed", update: TARGET, refusal });
      expect(run(refused, { type: "download_start", taskId: "s2" })).toBe(refused);
    }
    const failed = run(available, { type: "download_start", taskId: "s1" }, failedSwitch(null));
    expect(run(failed, { type: "download_start", taskId: "s2" }).phase).toMatchObject({ kind: "downloading", update: TARGET, taskId: "s2" });
  });

  it("后端信息没有普通更新时，带 switch 的 available、download_failed 不变；出现普通更新时让位，来处清掉", () => {
    const available = offered();
    const failed = run(available, { type: "download_start", taskId: "s1" }, failedSwitch(null));
    const refused = run(available, { type: "download_start", taskId: "s1" }, failedSwitch("below_floor"));
    for (const state of [available, failed, refused]) {
      const kept = run(state, { type: "info", info: info(WAITING) });
      expect(kept.phase).toBe(state.phase);
      expect(kept.switchReturn).toBe(UP_TO_DATE);
      const yielded = run(state, { type: "info", info: info({ ...WAITING, available: NEWER }) });
      expect(yielded.phase).toEqual({ kind: "available", update: NEWER });
      expect(yielded.switchReturn).toBeNull();
    }
    // 同一版号的普通更新也不接管切换的下载失败：它是另一回事
    expect(run(failed, { type: "info", info: info({ ...WAITING, available: { ...TARGET, switch: false } }) }).phase).toEqual({ kind: "available", update: { ...TARGET, switch: false } });
  });

  it("已下好的切换包：按 downloaded_intent 标 switch、通道取 downloaded_channel，进 ready、不进退出时安装；说明与日期借此前阶段里的同一版", () => {
    const downloaded = { ...WAITING, downloaded_version: "1.0.0-beta.4", downloaded_channel: "beta", downloaded_intent: "switch" } as const;
    const fromIdle = run(waitingAt({ kind: "idle" }), { type: "info", info: info(downloaded) });
    expect(fromIdle.phase).toEqual({ kind: "ready", update: { ...TARGET, notes: null, date: null } });
    const downloading = run(offered(), { type: "download_start", taskId: "s1" });
    const done = run(downloading, { type: "download_done", taskId: "s1", update: TARGET }, { type: "info", info: info(downloaded) });
    expect(done.phase).toEqual({ kind: "ready", update: TARGET });
    expect(showsUpdateDot(done, null)).toBe(true);
    // 后端的 available 补出的版本 switch 恒为假
    expect(run(INITIAL_UPDATER_STATE, { type: "info", info: info({ available: UPDATE }) }).phase).toEqual({ kind: "available", update: { ...UPDATE, switch: false } });
  });

  it("带 switch 的 ready 在后端不再报已下好的包时（取消切换之后）回到 idle；有普通更新时进 available", () => {
    const ready = run(waitingAt({ kind: "idle" }), { type: "info", info: info({ ...WAITING, downloaded_version: "1.0.0-beta.4", downloaded_channel: "beta", downloaded_intent: "switch" }) });
    expect(run(ready, { type: "info", info: info(WAITING) }).phase).toEqual({ kind: "idle" });
    expect(run(ready, { type: "info", info: info({ ...WAITING, available: NEWER }) }).phase).toEqual({ kind: "available", update: NEWER });
  });

  it("改更新通道：切换的各个阶段回到 idle，来处清掉；下载中不动", () => {
    const available = offered();
    const changed = info({ ...WAITING, preference: "dev", relation: "same" });
    for (const state of [available, run(available, { type: "download_start", taskId: "s1" }, failedSwitch(null)), run(available, { type: "download_start", taskId: "s1" }, failedSwitch("target_changed"))]) {
      const next = run(state, { type: "preference_changed", info: changed, generation: 3 });
      expect(next.phase).toEqual({ kind: "idle" });
      expect(next.switchReturn).toBeNull();
    }
    const downloading = run(available, { type: "download_start", taskId: "s1" });
    const kept = run(downloading, { type: "preference_changed", info: changed, generation: 3 });
    expect(kept.phase).toBe(downloading.phase);
    expect(kept.switchReturn).toBe(UP_TO_DATE);
  });

  it("提示点：切换目标在下好之前不亮，下好之后一直亮", () => {
    const available = offered();
    expect(showsUpdateDot(available, null)).toBe(false);
    expect(showsUpdateDot(run(available, { type: "download_start", taskId: "s1" }), null)).toBe(false);
    expect(showsUpdateDot(run(available, { type: "download_start", taskId: "s1" }, failedSwitch(null)), null)).toBe(false);
    expect(showsUpdateDot(at({ kind: "ready", update: TARGET }), null)).toBe(true);
    expect(showsUpdateDot(at({ kind: "installing", update: TARGET }), null)).toBe(true);
  });

  it("来处只在带 switch 的 available、downloading、download_failed 里有值；切换目标从别的路进来是违约，直接抛出", () => {
    const flagged = (phase: UpdaterPhase) => isSwitchPhase(phase);
    expect(flagged({ kind: "idle" })).toBe(false);
    expect(flagged({ kind: "available", update: NEWER })).toBe(false);
    expect(flagged({ kind: "ready", update: TARGET })).toBe(true);
    expect(() => run(waitingAt({ kind: "idle" }), { type: "check_start" }, { type: "check_done", update: TARGET, at: 1 })).toThrow("却没记着点「切换到…」之前的阶段");
    expect(() => run(waitingAt({ kind: "idle" }), { type: "info", info: info({ ...WAITING, available: TARGET }) })).toThrow("却没记着点「切换到…」之前的阶段");
  });
});
