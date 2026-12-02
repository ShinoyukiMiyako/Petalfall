import { describe, expect, it } from "vitest";
import { mulberry32 } from "../../../art/illustrations/seed";
import type { SwitchJudgmentDto, SwitchState } from "../../../ipc/system";
import { APP_NAME } from "../../../lib/app-info";
import { INITIAL_UPDATER_STATE, type DownloadRefusal, type UpdateInfo, type UpdaterChannels, type UpdaterPhase, type UpdaterState } from "../../../state/updater/machine";
import {
  aroundPercent,
  channelChangeCost,
  channelChoice,
  downloadSub,
  PERCENT_SLOT,
  switchRowView,
  updateCardView,
  versionCore,
  type CardContext,
  type CardView,
  type SwitchRowContext,
  type SwitchRowView,
} from "./update-view";

const UPDATE: UpdateInfo = { version: "0.3.0", current_version: "0.2.0", notes: null, date: new Date(2026, 9, 28, 12).getTime(), channel: "stable", switch: false };
const NOW = new Date(2026, 9, 31, 12).getTime();

const CTX: CardContext = { checkUpdates: true, skippedVersion: null, now: NOW, online: true, gameRunning: false };

/** 只有一条线时的通道信息：包与偏好都是正式版，本次会话还没取过清单、没拒过版本。 */
const SAME_STABLE: UpdaterChannels = { package_channel: "stable", preference: "stable", relation: "same", channel_heads: [], refused: [], switch: null };

function state(phase: UpdaterPhase, channels: UpdaterChannels = SAME_STABLE, currentVersion = "0.2.0"): UpdaterState {
  return { ...INITIAL_UPDATER_STATE, currentVersion, channels, phase };
}

/** 下载中的次句按上报的原值拼出来的样子（组件里换成节流后的已下大小）。 */
function progressSub(view: CardView): string {
  if (view.progress === null) throw new Error("下载中应当给出次句素材");
  return downloadSub(view.progress);
}

describe("更新卡各阶段", () => {
  it("未检查：写当前版本与自动检查开关；断网时检查按钮带原因禁用", () => {
    const view = updateCardView(state({ kind: "idle" }), CTX);
    expect([view.title, view.sub, view.button.label, view.button.action]).toEqual(["当前版本 0.2.0", "已开启启动时自动检查", "检查更新", "check"]);
    expect(updateCardView(state({ kind: "idle" }), { ...CTX, checkUpdates: false }).sub).toBe("自动检查已关闭");
    expect(updateCardView(state({ kind: "idle" }), { ...CTX, online: false }).button.disabledReason).toBe("联网后才能使用");
  });

  it("检查中：按钮转圈；已是最新：写相对时间", () => {
    const checking = updateCardView(state({ kind: "checking" }), CTX);
    expect([checking.title, checking.sub, checking.button.loading]).toEqual(["正在检查…", null, true]);
    const fresh = updateCardView(state({ kind: "up_to_date", checkedAt: NOW - 5 * 60_000 }), CTX);
    expect([fresh.title, fresh.sub]).toEqual(["已是最新版本", "上次检查：5 分钟前"]);
  });

  it("有更新：强调色主句、发布日期，主按钮打开面板；跳过的版本追加说明；没有日期时只写跳过", () => {
    const view = updateCardView(state({ kind: "available", update: UPDATE }), CTX);
    expect([view.title, view.accent, view.sub, view.button.variant, view.button.action]).toEqual(["有新版本 0.3.0", true, "发布于 2026年10月28日", "primary", "open_panel"]);
    expect(updateCardView(state({ kind: "available", update: UPDATE }), { ...CTX, skippedVersion: "0.3.0" }).sub).toBe("发布于 2026年10月28日 · 已跳过此版本");
    expect(updateCardView(state({ kind: "available", update: { ...UPDATE, date: null } }), CTX).sub).toBeNull();
    expect(updateCardView(state({ kind: "available", update: { ...UPDATE, date: null } }), { ...CTX, skippedVersion: "0.3.0" }).sub).toBe("已跳过此版本");
  });

  it("下载中：已知总量时写百分比与字节，未知时只写已下载字节", () => {
    const known = updateCardView(state({ kind: "downloading", update: UPDATE, taskId: "t", bytes: 4 * 1024 * 1024, totalBytes: 16 * 1024 * 1024, source: null }), CTX);
    expect([known.title, progressSub(known), known.button.label]).toEqual(["正在下载 0.3.0 · 25%", "4.0 MB / 16.0 MB", "查看进度"]);
    const unknown = updateCardView(state({ kind: "downloading", update: UPDATE, taskId: "t", bytes: 2048, totalBytes: null, source: null }), CTX);
    expect([unknown.title, progressSub(unknown)]).toEqual(["正在下载 0.3.0", "2.0 KB"]);
  });

  it("下载中：次句不在纯函数里定稿，交出原始字节与总量；拼句子用调用方给的已下大小，主句的百分比仍按上报的原值", () => {
    const view = updateCardView(state({ kind: "downloading", update: UPDATE, taskId: "t", bytes: 12 * 1024 * 1024, totalBytes: 16 * 1024 * 1024, source: null }), CTX);
    expect([view.sub, view.progress]).toEqual([
      null,
      { bytes: 12 * 1024 * 1024, totalBytes: 16 * 1024 * 1024, switched: null, percent: { value: 0.75, track: "t:0", before: "正在下载 0.3.0 · ", after: "" } },
    ]);
    expect(view.title).toBe("正在下载 0.3.0 · 75%");
    if (view.progress === null) throw new Error("下载中应当给出次句素材");
    expect(downloadSub({ ...view.progress, bytes: 3 * 1024 * 1024 })).toBe("3.0 MB / 16.0 MB");
    // 其余阶段没有次句素材
    expect(updateCardView(state({ kind: "available", update: UPDATE }), CTX).progress).toBeNull();
    expect(updateCardView(state({ kind: "ready", update: UPDATE }), CTX).progress).toBeNull();
  });

  it("已下载：主按钮安装；游戏运行中带原因禁用", () => {
    const ready = updateCardView(state({ kind: "ready", update: UPDATE }), CTX);
    expect([ready.title, ready.button.label, ready.button.variant, ready.button.disabledReason]).toEqual(["0.3.0 已下载，等待安装", "重启并安装", "primary", undefined]);
    expect(updateCardView(state({ kind: "ready", update: UPDATE }), { ...CTX, gameRunning: true }).button.disabledReason).toBe("游戏正在运行，请结束游戏后再安装");
  });

  it("退出时安装、检查失败、下载失败、不支持", () => {
    const onExit = updateCardView(state({ kind: "install_on_exit", update: UPDATE }), CTX);
    expect([onExit.button.label, onExit.button.variant, onExit.button.action]).toEqual(["立即安装", "secondary", "install"]);
    const failed = updateCardView(state({ kind: "check_failed", message: "清单里没有这个平台", network: null, staleChannel: null }), CTX);
    expect([failed.title, failed.sub, failed.subIsError, failed.button.label]).toEqual(["检查更新失败", "清单里没有这个平台", true, "重试"]);
    const signature = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: "x", signature: true, network: null, sourcesTried: 1, refusal: null }), CTX);
    expect([signature.sub, signature.raw]).toEqual(["下载失败：更新包签名校验未通过，已丢弃，不会安装", null]);
    const unsupported = updateCardView(state({ kind: "unsupported", reason: "debug_build" }), CTX);
    expect([unsupported.title, unsupported.sub, unsupported.button.disabled]).toEqual(["当前环境不支持自动更新", "开发环境或调试模式下不检查更新", true]);
  });

  it("检查失败是网络层的：主句按种类写中文说明，英文原文放进可选中的次句，按钮仍是重试", () => {
    const raw = "error sending request for url (https://petalfall.org/updates/latest.json)";
    const connect = updateCardView(state({ kind: "check_failed", message: raw, network: "connect", staleChannel: null }), CTX);
    expect([connect.title, connect.sub, connect.subIsError, connect.button.label, connect.button.action]).toEqual(["无法连接更新服务器", raw, true, "重试", "check"]);
    const timeout = updateCardView(state({ kind: "check_failed", message: raw, network: "timeout", staleChannel: null }), CTX);
    expect([timeout.title, timeout.sub, timeout.subIsError]).toEqual(["更新服务器无响应", raw, true]);
  });

  it("更新域名 TLS 不通时后端标 connect：主句全是中文，也不把原因说成用户的网络", () => {
    const { title } = updateCardView(state({ kind: "check_failed", message: "error sending request", network: "connect", staleChannel: null }), CTX);
    expect(title).not.toMatch(/[A-Za-z]/);
    expect(title).not.toContain("网络");
  });

  it("下载失败是网络层的：次句按种类写中文原因，英文原文另放一行，主句与按钮不变", () => {
    const raw = "error sending request for url (https://petalfall.org/updates/setup-0.3.0.exe)";
    const connect = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: "connect", sourcesTried: 1, refusal: null }), CTX);
    expect([connect.title, connect.accent, connect.sub, connect.subIsError, connect.raw, connect.button.action]).toEqual(["有新版本 0.3.0", true, "下载失败：无法连接更新服务器", false, raw, "open_panel"]);
    const timeout = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: "timeout", sourcesTried: 1, refusal: null }), CTX);
    expect([timeout.sub, timeout.raw]).toEqual(["下载失败：更新服务器无响应", raw]);
  });

  it("下载中换过源：次句在字节后面说换用了第几个备用源，不写源的短名；还在用第一个源时不提", () => {
    const downloading = (source: { index: number; count: number; name: string } | null, totalBytes: number | null) =>
      updateCardView(state({ kind: "downloading", update: UPDATE, taskId: "t", bytes: 4 * 1024 * 1024, totalBytes, source }), CTX);
    const switched = downloading({ index: 1, count: 4, name: "hk" }, 16 * 1024 * 1024);
    expect([switched.title, progressSub(switched)]).toEqual(["正在下载 0.3.0 · 25%", "4.0 MB / 16.0 MB · 已切换到备用下载源（2/4）"]);
    expect(progressSub(switched)).not.toContain("hk");
    expect(progressSub(downloading({ index: 3, count: 4, name: "github" }, null))).toBe("4.0 MB · 已切换到备用下载源（4/4）");
    expect(progressSub(downloading({ index: 0, count: 4, name: "cn" }, 16 * 1024 * 1024))).toBe("4.0 MB / 16.0 MB");
    expect(progressSub(downloading(null, 16 * 1024 * 1024))).toBe("4.0 MB / 16.0 MB");
  });

  it("下载中主句的百分数：总量已知才有；平滑按任务与源分段，换任务或换源从新值起算，还没报过源算第一个源", () => {
    const MB = 1024 * 1024;
    const percentOf = (taskId: string, bytes: number, totalBytes: number | null, source: { index: number; count: number; name: string } | null) => {
      const { progress } = updateCardView(state({ kind: "downloading", update: UPDATE, taskId, bytes, totalBytes, source }), CTX);
      if (progress === null) throw new Error("下载中应当给出次句素材");
      return progress.percent;
    };
    expect(percentOf("a", 4 * MB, 16 * MB, null)).toEqual({ value: 0.25, track: "a:0", before: "正在下载 0.3.0 · ", after: "" });
    expect(percentOf("a", 4 * MB, 16 * MB, { index: 0, count: 4, name: "cn" })?.track).toBe("a:0");
    for (const index of [1, 2, 3]) {
      expect(percentOf("a", 2 * MB, 16 * MB, { index, count: 4, name: "hk" })).toEqual({ value: 0.125, track: `a:${index}`, before: "正在下载 0.3.0 · ", after: "" });
    }
    expect(percentOf("b", 4 * MB, 16 * MB, null)?.track).toBe("b:0");
    // 重传超出声明大小时截到 100%，与进度条一致
    expect(percentOf("a", 17 * MB, 16 * MB, null)?.value).toBe(1);
    expect([percentOf("a", 4 * MB, null, null), percentOf("a", 0, 0, null)]).toEqual([null, null]);
  });

  it("主句按百分数的占位切成前后两段，占位不是恰好一处就报错", () => {
    expect(aroundPercent(`正在下载 0.3.0 · ${PERCENT_SLOT}`)).toEqual(["正在下载 0.3.0 · ", ""]);
    expect(aroundPercent(`已完成${PERCENT_SLOT}，请稍候`)).toEqual(["已完成", "，请稍候"]);
    expect(() => aroundPercent("正在下载 0.3.0")).toThrow("百分数应当恰好出现一次，实为 0 次");
    expect(() => aroundPercent(`${PERCENT_SLOT} · ${PERCENT_SLOT}`)).toThrow("百分数应当恰好出现一次，实为 2 次");
  });

  it("试过多个下载源、全都败在网络层：次句说所有下载源，逐源原文另放一行", () => {
    const raw = "cn：error sending request for url (https://dl.petalfall.org/a.exe)\nhk：operation timed out";
    const connect = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: "connect", sourcesTried: 2, refusal: null }), CTX);
    expect([connect.title, connect.sub, connect.subIsError, connect.raw]).toEqual(["有新版本 0.3.0", "下载失败：所有下载源均无法连接或无响应", false, raw]);
    const timeout = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: "timeout", sourcesTried: 4, refusal: null }), CTX);
    expect([timeout.sub, timeout.raw]).toEqual(["下载失败：所有下载源均无响应", raw]);
  });

  it("试过多个下载源、不全是网络层失败：次句写试了几个源都没下完；签名不符仍是固定说法", () => {
    const raw = "cn：error sending request\nhk：Download request failed with status: 404 Not Found\nglobal：too large";
    const mixed = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: null, sourcesTried: 3, refusal: null }), CTX);
    expect([mixed.sub, mixed.raw]).toEqual(["下载失败：3 个下载源均未能完成下载", raw]);
    const signature = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: true, network: null, sourcesTried: 3, refusal: null }), CTX);
    expect([signature.sub, signature.raw]).toEqual(["下载失败：更新包签名校验未通过，已丢弃，不会安装", null]);
  });

  it("下载失败不是网络层的：次句只说下载失败，不把后端原文拼进中文句子", () => {
    const raw = "`Download request failed with status: 503 Service Unavailable`";
    const other = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: raw, signature: false, network: null, sourcesTried: 1, refusal: null }), CTX);
    expect([other.sub, other.raw]).toEqual(["下载失败", raw]);
  });

  it("签名不符优先于网络种类：原因固定，不另放原文", () => {
    const signature = updateCardView(state({ kind: "download_failed", update: UPDATE, reason: "x", signature: true, network: "connect", sourcesTried: 1, refusal: null }), CTX);
    expect([signature.sub, signature.raw]).toEqual(["下载失败：更新包签名校验未通过，已丢弃，不会安装", null]);
  });

  it("只有下载失败才有另放的原文：检查失败的原文就是次句", () => {
    const failed = updateCardView(state({ kind: "check_failed", message: "清单里没有这个平台", network: null, staleChannel: null }), CTX);
    expect([failed.sub, failed.raw]).toEqual(["清单里没有这个平台", null]);
  });

  it("不支持更新的原因分开说：发布构建没配签名公钥时不说成是开发环境", () => {
    const pubkey = updateCardView(state({ kind: "unsupported", reason: "missing_pubkey" }), CTX);
    expect([pubkey.title, pubkey.sub, pubkey.button.disabled]).toEqual(["当前环境不支持自动更新", "此版本未配置更新签名公钥，无法校验更新包，因此不检查更新", true]);
    expect(() => updateCardView(state({ kind: "unsupported", reason: null }), CTX)).toThrow("没有给出原因");
  });

  it("不支持更新的原因分开说：没要求签名带版本号时说清防不住换成旧版本，不说成没配公钥", () => {
    const unsigned = updateCardView(state({ kind: "unsupported", reason: "signed_version_not_required" }), CTX);
    expect([unsigned.title, unsigned.sub, unsigned.button.label, unsigned.button.disabled]).toEqual([
      "当前环境不支持自动更新",
      "此版本未要求更新包签名包含版本号，无法防止被替换为旧版本，因此不检查更新",
      "检查更新",
      true,
    ]);
    const subs = (["debug_build", "missing_pubkey", "signed_version_not_required", "downgrades_allowed", "unknown_channel"] as const).map((reason) => updateCardView(state({ kind: "unsupported", reason }), CTX).sub);
    expect(new Set(subs).size).toBe(5);
  });

  it("配置允许装旧版本时同样不检查，说清防不住换成旧版本", () => {
    const downgrades = updateCardView(state({ kind: "unsupported", reason: "downgrades_allowed" }), CTX);
    expect([downgrades.title, downgrades.sub, downgrades.button.disabled]).toEqual([
      "当前环境不支持自动更新",
      "此版本的更新配置允许安装与当前相同或更旧的版本，无法防止被替换为旧版本，因此不检查更新",
      true,
    ]);
  });

  it("版本号认不出发布通道时同样不检查，说清是认不出通道，不说成签名或配置的问题", () => {
    const unknown = updateCardView(state({ kind: "unsupported", reason: "unknown_channel" }), CTX);
    expect([unknown.title, unknown.sub, unknown.button.label, unknown.button.disabled]).toEqual([
      "当前环境不支持自动更新",
      "无法从此版本的版本号识别发布通道，更新来源未知，因此不检查更新",
      "检查更新",
      true,
    ]);
  });

  it("后端信息到达之前不该渲染", () => {
    expect(() => updateCardView({ ...INITIAL_UPDATER_STATE }, CTX)).toThrow("更新信息到达之前");
  });
});

/** 状态行的主句、次句、按钮文字与动作。 */
function line(view: CardView): [string, string | null, string, string] {
  return [view.title, view.sub, view.button.label, view.button.action];
}

const THREE_MINUTES_AGO = NOW - 3 * 60_000;

/** 预览版的包在等测试版追上来。 */
const DEV_WAITS_BETA: UpdaterChannels = { package_channel: "dev", preference: "beta", relation: "waiting", channel_heads: [], refused: [], switch: null };

const STABLE_NOT_PUBLISHED = { channel: "stable", state: "not_published", version: null, date: null } as const;

describe("状态行按通道换的说法", () => {
  describe("正式版尚未发布", () => {
    it("偏好是正式版、它的清单确认还没有发布：未检查时只说发布之前收不到更新，已是最新时再接检查时间", () => {
      const channels: UpdaterChannels = { ...SAME_STABLE, channel_heads: [STABLE_NOT_PUBLISHED] };
      expect(line(updateCardView(state({ kind: "idle" }, channels), CTX))).toEqual(["正式版尚未发布", "发布前不会收到任何更新", "检查更新", "check"]);
      expect(line(updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels), CTX))).toEqual([
        "正式版尚未发布",
        "发布前不会收到任何更新 · 上次检查：3 分钟前",
        "检查更新",
        "check",
      ]);
    });

    it("等正式版追上来时它还没发布：先说还没发布，不写要等到哪一版", () => {
      const channels: UpdaterChannels = { package_channel: "beta", preference: "stable", relation: "waiting", channel_heads: [STABLE_NOT_PUBLISHED], refused: [], switch: null };
      const view = updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels, "1.0.0-beta.3"), CTX);
      expect([view.title, view.sub]).toEqual(["正式版尚未发布", "发布前不会收到任何更新 · 上次检查：3 分钟前"]);
    });

    it("只在偏好是正式版时说：测试版的人看到正式版没发布照常是已是最新；正式版已发布时也照常", () => {
      const beta: UpdaterChannels = { package_channel: "beta", preference: "beta", relation: "same", channel_heads: [{ channel: "beta", state: "published", version: "1.0.0-beta.3", date: null }, STABLE_NOT_PUBLISHED], refused: [], switch: null };
      expect(updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, beta, "1.0.0-beta.3"), CTX).title).toBe("已是最新版本");
      const published: UpdaterChannels = { ...SAME_STABLE, channel_heads: [{ channel: "stable", state: "published", version: "0.2.0", date: null }] };
      expect(line(updateCardView(state({ kind: "idle" }, published), CTX))).toEqual(["当前版本 0.2.0", "已开启启动时自动检查", "检查更新", "check"]);
      // 取不到或旧于本机记录都不是「还没发布」
      for (const failed of ["failed", "stale"] as const) {
        const head = { channel: "stable", state: failed, version: null, date: null } as const;
        expect(updateCardView(state({ kind: "idle" }, { ...SAME_STABLE, channel_heads: [head] }), CTX).title).toBe("当前版本 0.2.0");
      }
    });
  });

  describe("暂无可安装的新版本（已是最新时）", () => {
    it("取最后一条普通更新被拒的记录，换通道被拒的不算", () => {
      const channels: UpdaterChannels = {
        ...SAME_STABLE,
        refused: [
          { version: "0.3.0", channel: "stable", reason: "preference_unsaved", intent: "update" },
          { version: "0.4.0", channel: "stable", reason: "data_too_new", intent: "update" },
          { version: "0.5.0-beta.1", channel: "beta", reason: "data_too_new", intent: "switch" },
        ],
      };
      expect(line(updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels), CTX))).toEqual([
        "暂无可安装的新版本",
        "0.4.0 无法读取本机数据 · 上次检查：3 分钟前",
        "检查更新",
        "check",
      ]);
    });

    it("跟随别的通道时没能保存偏好：写出那一版所属的线", () => {
      const channels: UpdaterChannels = { ...SAME_STABLE, package_channel: "beta", preference: "beta", refused: [{ version: "1.0.0", channel: "stable", reason: "preference_unsaved", intent: "update" }] };
      const view = updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels, "1.0.0-beta.3"), CTX);
      expect([view.title, view.sub]).toEqual(["暂无可安装的新版本", "未能保存更新通道，本次暂不安装正式版 1.0.0 · 上次检查：3 分钟前"]);
    });

    it("只有换通道被拒的记录时照常是已是最新；未检查时不说被拒", () => {
      const switchOnly: UpdaterChannels = { ...SAME_STABLE, refused: [{ version: "0.5.0-beta.1", channel: "beta", reason: "target_unsupported", intent: "switch" }] };
      expect(updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, switchOnly), CTX).title).toBe("已是最新版本");
      const refused: UpdaterChannels = { ...SAME_STABLE, refused: [{ version: "0.4.0", channel: "stable", reason: "data_too_new", intent: "update" }] };
      expect(updateCardView(state({ kind: "idle" }, refused), CTX).title).toBe("当前版本 0.2.0");
    });

    it("等待中被拒的排在等待前面：「需要等待」那句这时已经不成立", () => {
      const channels: UpdaterChannels = { ...DEV_WAITS_BETA, refused: [{ version: "1.0.0", channel: "stable", reason: "data_too_new", intent: "update" }] };
      const view = updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels, "1.0.0-dev.60"), CTX);
      expect([view.title, view.sub]).toEqual(["暂无可安装的新版本", "1.0.0 无法读取本机数据 · 上次检查：3 分钟前"]);
    });
  });

  describe("更慢的线暂无可升级版本", () => {
    it("写明要等到的正式版与在那之前收不到哪条线的更新；已是最新时再接检查时间", () => {
      expect(line(updateCardView(state({ kind: "idle" }, DEV_WAITS_BETA, "1.0.0-dev.60"), CTX))).toEqual([
        "测试版暂无可升级版本",
        "需要等待正式版 1.0.0 发布，在此之前不会收到预览版的更新",
        "检查更新",
        "check",
      ]);
      const view = updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, DEV_WAITS_BETA, "1.0.0-dev.60"), CTX);
      expect([view.title, view.sub]).toEqual(["测试版暂无可升级版本", "需要等待正式版 1.0.0 发布，在此之前不会收到预览版的更新 · 上次检查：3 分钟前"]);
    });

    it("测试版的包等正式版：收不到的是测试版的更新", () => {
      const channels: UpdaterChannels = { package_channel: "beta", preference: "stable", relation: "waiting", channel_heads: [], refused: [], switch: null };
      const view = updateCardView(state({ kind: "idle" }, channels, "1.1.0-beta.2"), CTX);
      expect([view.title, view.sub]).toEqual(["正式版暂无可升级版本", "需要等待正式版 1.1.0 发布，在此之前不会收到测试版的更新"]);
    });

    it("同一阶段不在等待时照旧：偏好更快（跟随）与相同都不换说法", () => {
      for (const channels of [
        { package_channel: "beta", preference: "dev", relation: "following", channel_heads: [], refused: [], switch: null },
        { package_channel: "beta", preference: "beta", relation: "same", channel_heads: [], refused: [], switch: null },
      ] satisfies UpdaterChannels[]) {
        expect(line(updateCardView(state({ kind: "idle" }, channels, "1.0.0-beta.3"), CTX))).toEqual(["当前版本 1.0.0-beta.3", "已开启启动时自动检查", "检查更新", "check"]);
        expect(updateCardView(state({ kind: "up_to_date", checkedAt: THREE_MINUTES_AGO }, channels, "1.0.0-beta.3"), CTX).title).toBe("已是最新版本");
      }
    });

    it.each([7, 42, 20261110])("种子 %i：要等到的正式版号就是当前版本的核心号，三种形状都照写", (seed) => {
      const random = mulberry32(seed);
      const part = () => String(Math.floor(random() * 4_294_967_296));
      // 边界：全 0 与最小的序号
      const versions = ["0.0.0", "0.0.0-dev.0", "0.0.0-beta.0"];
      for (let i = 0; i < 30; i++) {
        const core = `${part()}.${part()}.${part()}`;
        versions.push([core, `${core}-dev.${part()}`, `${core}-beta.${part()}`][Math.floor(random() * 3)]);
      }
      for (const version of versions) {
        const core = version.split("-")[0];
        expect(versionCore(version)).toBe(core);
        expect(updateCardView(state({ kind: "idle" }, DEV_WAITS_BETA, version), CTX).sub).toBe(`需要等待正式版 ${core} 发布，在此之前不会收到预览版的更新`);
      }
    });
  });

  it("偏好通道的更新源还没跟上：写中文说法与过一阵再查，不放后端原文，按钮是重试", () => {
    const view = updateCardView(state({ kind: "check_failed", message: "beta 的更新源给出的 1.0.0-beta.2 比这台电脑见过的 1.0.0-beta.3 旧", network: null, staleChannel: "beta" }), CTX);
    expect(line(view)).toEqual(["测试版的更新源尚未同步", "该更新源返回的版本比本机此前获取的版本旧。请稍后重试", "重试", "check"]);
    expect([view.subIsError, view.raw, view.accent]).toEqual([false, null, false]);
    expect(updateCardView(state({ kind: "check_failed", message: "x", network: null, staleChannel: "stable" }), { ...CTX, online: false }).button.disabledReason).toBe("联网后才能使用");
  });

  describe("有新版本，属于别的线", () => {
    const beta: UpdateInfo = { ...UPDATE, version: "0.3.0-beta.1", channel: "beta" };

    it("次句开头写出它属于哪条线，再接发布日期与跳过；主句与按钮同普通更新", () => {
      const view = updateCardView(state({ kind: "available", update: beta }), CTX);
      expect([view.title, view.accent, view.sub, view.button.label, view.button.variant, view.button.action]).toEqual([
        "有新版本 0.3.0-beta.1",
        true,
        "属于测试版 · 发布于 2026年10月28日",
        "查看更新",
        "primary",
        "open_panel",
      ]);
      expect(updateCardView(state({ kind: "available", update: beta }), { ...CTX, skippedVersion: "0.3.0-beta.1" }).sub).toBe("属于测试版 · 发布于 2026年10月28日 · 已跳过此版本");
      expect(updateCardView(state({ kind: "available", update: { ...beta, date: null } }), CTX).sub).toBe("属于测试版");
    });

    it("跟随到更慢的线（预览版的包收到正式版）同样写出；属于包的通道时不写", () => {
      const dev: UpdaterChannels = { package_channel: "dev", preference: "dev", relation: "same", channel_heads: [], refused: [], switch: null };
      expect(updateCardView(state({ kind: "available", update: { ...UPDATE, version: "1.0.0" } }, dev, "1.0.0-dev.60"), CTX).sub).toBe("属于正式版 · 发布于 2026年10月28日");
      expect(updateCardView(state({ kind: "available", update: { ...UPDATE, version: "1.1.0-dev.1", channel: "dev" } }, dev, "1.0.0-dev.60"), CTX).sub).toBe("发布于 2026年10月28日");
    });
  });

  it("普通更新下好后被拒：不说下载失败，原因后面接已丢弃，按钮是检查更新、不打开面板", () => {
    const view = updateCardView(state({ kind: "download_failed", update: { ...UPDATE, version: "1.0.0" }, reason: "读不了", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" }), CTX);
    expect(line(view)).toEqual(["暂无可安装的新版本", "1.0.0 无法读取本机数据，已丢弃", "检查更新", "check"]);
    expect([view.accent, view.raw, view.subIsError, view.button.variant]).toEqual([false, null, false, "secondary"]);
    expect(updateCardView(state({ kind: "download_failed", update: UPDATE, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" }), { ...CTX, online: false }).button.disabledReason).toBe(
      "联网后才能使用",
    );
  });

  it("支持自更新却没给出包的通道是后端违约：报错，不猜成哪条线", () => {
    const broken: UpdaterChannels = { package_channel: null, preference: null, relation: null, channel_heads: [], refused: [], switch: null };
    expect(() => updateCardView(state({ kind: "idle" }, broken), CTX)).toThrow("支持自更新时 updater_info 应给出包的通道");
    expect(() => updateCardView(state({ kind: "available", update: UPDATE }, broken), CTX)).toThrow("支持自更新时 updater_info 应给出包的通道");
  });
});

describe("更新通道选项块的取值", () => {
  it("勾选后端给的生效偏好、标出包的通道；只在安装中整组不可用", () => {
    expect(channelChoice(state({ kind: "idle" }, DEV_WAITS_BETA, "1.0.0-dev.60"))).toEqual({ preference: "beta", packageChannel: "dev", locked: false });
    for (const phase of [{ kind: "checking" }, { kind: "ready", update: UPDATE }, { kind: "downloading", update: UPDATE, taskId: "t", bytes: 0, totalBytes: null, source: null }] satisfies UpdaterPhase[]) {
      expect(channelChoice(state(phase))?.locked).toBe(false);
    }
    expect(channelChoice(state({ kind: "installing", update: UPDATE }))).toEqual({ preference: "stable", packageChannel: "stable", locked: true });
  });

  it("不支持自更新时没有选项块：包的通道认得出来也一样，认不出时同样", () => {
    expect(channelChoice(state({ kind: "unsupported", reason: "missing_pubkey" }))).toBeNull();
    expect(channelChoice(state({ kind: "unsupported", reason: "unknown_channel" }, { package_channel: null, preference: null, relation: null, channel_heads: [], refused: [], switch: null }))).toBeNull();
  });

  it("改通道前要确认的只有正在下载与已下好（含退出时安装）：带上会丢掉的那一版", () => {
    expect(channelChangeCost({ kind: "downloading", update: UPDATE, taskId: "t", bytes: 0, totalBytes: null, source: null })).toEqual({ version: "0.3.0", switchChannel: null, downloading: true });
    expect(channelChangeCost({ kind: "ready", update: UPDATE })).toEqual({ version: "0.3.0", switchChannel: null, downloading: false });
    expect(channelChangeCost({ kind: "install_on_exit", update: UPDATE })).toEqual({ version: "0.3.0", switchChannel: null, downloading: false });
    for (const phase of [
      { kind: "idle" },
      { kind: "checking" },
      { kind: "up_to_date", checkedAt: NOW },
      { kind: "check_failed", message: "x", network: null, staleChannel: null },
      { kind: "available", update: UPDATE },
      { kind: "download_failed", update: UPDATE, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: null },
    ] satisfies UpdaterPhase[]) {
      expect(channelChangeCost(phase)).toBeNull();
    }
  });

  it("下载中或已下好的是切换包：带上它所属的通道，确认框据此写通道名；普通更新的通道为空，只写版本", () => {
    expect(channelChangeCost({ kind: "downloading", update: BETA5, taskId: "s", bytes: 0, totalBytes: null, source: null })).toEqual({ version: "1.0.0-beta.5", switchChannel: "beta", downloading: true });
    expect(channelChangeCost({ kind: "ready", update: BETA5 })).toEqual({ version: "1.0.0-beta.5", switchChannel: "beta", downloading: false });
    expect(channelChangeCost({ kind: "ready", update: { ...BETA5, switch: false } })).toEqual({ version: "1.0.0-beta.5", switchChannel: null, downloading: false });
    // 还没下的切换目标与普通更新一样直接写
    expect(channelChangeCost({ kind: "available", update: BETA5 })).toBeNull();
    expect(channelChangeCost({ kind: "download_failed", update: BETA5, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: null })).toBeNull();
  });
});

/** 预览版 1.0.0-dev.60 的包在等测试版；测试版此刻的版本 1.0.0-beta.5 是切换目标。 */
const DEV60 = "1.0.0-dev.60";
const BETA5: UpdateInfo = { version: "1.0.0-beta.5", current_version: DEV60, notes: "测试版的说明", date: new Date(2026, 10, 20, 12).getTime(), channel: "beta", switch: true };

function judged(stateOf: SwitchState, version: string | null = "1.0.0-beta.5", target: SwitchJudgmentDto["target_channel"] = "beta"): SwitchJudgmentDto {
  return { target_channel: target, state: stateOf, version, date: null };
}

const waitingFor = (judgment: SwitchJudgmentDto | null): UpdaterChannels => ({ ...DEV_WAITS_BETA, switch: judgment });

describe("状态行：立即切换的各阶段", () => {
  const MB = 1024 * 1024;
  const withSwitch = (phase: UpdaterPhase) => state(phase, waitingFor(judged("ready")), DEV60);

  it("可以切换：强调色主句写切换到哪条线的哪一版，次句说它比当前旧，不写日期与跳过；按钮「查看」打开面板", () => {
    const view = updateCardView(withSwitch({ kind: "available", update: BETA5 }), CTX);
    expect([...line(view), view.accent, view.button.variant]).toEqual(["可切换到测试版 1.0.0-beta.5", "此版本比当前安装的版本旧", "查看", "open_panel", true, "primary"]);
    expect(updateCardView(withSwitch({ kind: "available", update: BETA5 }), { ...CTX, skippedVersion: "1.0.0-beta.5" }).sub).toBe("此版本比当前安装的版本旧");
  });

  it("下载中：主句与平滑百分数的前后两段都带通道名；总量未知只写版本，换源说明照常；按钮「查看进度」", () => {
    const known = updateCardView(withSwitch({ kind: "downloading", update: BETA5, taskId: "s", bytes: 4 * MB, totalBytes: 16 * MB, source: null }), CTX);
    expect([known.title, progressSub(known), known.button.label, known.button.action]).toEqual(["正在下载测试版 1.0.0-beta.5 · 25%", "4.0 MB / 16.0 MB", "查看进度", "open_panel"]);
    expect(known.progress?.percent).toEqual({ value: 0.25, track: "s:0", before: "正在下载测试版 1.0.0-beta.5 · ", after: "" });
    const unknown = updateCardView(withSwitch({ kind: "downloading", update: BETA5, taskId: "s", bytes: 2048, totalBytes: null, source: { index: 1, count: 4, name: "hk" } }), CTX);
    expect([unknown.title, progressSub(unknown), unknown.progress?.percent]).toEqual(["正在下载测试版 1.0.0-beta.5", "2.0 KB · 已切换到备用下载源（2/4）", null]);
  });

  it("下载失败、能重试：主句说未能切换，次句是失败摘要、原文另放，不用强调色；按钮「查看」打开面板", () => {
    const raw = "error sending request for url (https://petalfall.org/updates/setup-1.0.0-beta.5.exe)";
    const view = updateCardView(withSwitch({ kind: "download_failed", update: BETA5, reason: raw, signature: false, network: "connect", sourcesTried: 1, refusal: null }), CTX);
    expect([...line(view), view.raw, view.accent, view.subIsError]).toEqual(["未能切换到测试版 1.0.0-beta.5", "下载失败：无法连接更新服务器", "查看", "open_panel", raw, false, false]);
    const signature = updateCardView(withSwitch({ kind: "download_failed", update: BETA5, reason: raw, signature: true, network: null, sourcesTried: 1, refusal: null }), CTX);
    expect([signature.sub, signature.raw]).toEqual(["下载失败：更新包签名校验未通过，已丢弃，不会安装", null]);
  });

  it.each([
    ["data_too_new", "此版本无法读取本机数据，已丢弃，不会安装。"],
    ["target_unsupported", "此版本不支持直接切换，已丢弃，不会安装。需要等待测试版发布下一个版本。"],
    ["below_floor", "测试版的更新源尚未同步，未下载。请稍后重试。"],
    ["target_changed", "测试版的版本已变化，未下载。请关闭此面板，重新查看可切换的版本。"],
  ] satisfies [DownloadRefusal, string][])("切换被拒（%s）：次句是与面板同一句的原因，没有另放的原文，按钮仍打开面板", (refusal, sub) => {
    const view = updateCardView(withSwitch({ kind: "download_failed", update: BETA5, reason: "x", signature: false, network: null, sourcesTried: 1, refusal }), CTX);
    expect([...line(view), view.raw]).toEqual(["未能切换到测试版 1.0.0-beta.5", sub, "查看", "open_panel", null]);
  });

  it("已下好：主句说等待切换，次句说切换时启动器将短暂关闭；按钮「重启并切换」，游戏运行中带原因禁用", () => {
    const ready = updateCardView(withSwitch({ kind: "ready", update: BETA5 }), CTX);
    expect([...line(ready), ready.button.variant, ready.button.disabledReason]).toEqual(["测试版 1.0.0-beta.5 已下载，等待切换", `切换时${APP_NAME}将短暂关闭`, "重启并切换", "install", "primary", undefined]);
    expect(updateCardView(withSwitch({ kind: "ready", update: BETA5 }), { ...CTX, gameRunning: true }).button.disabledReason).toBe("游戏正在运行，请结束游戏后再安装");
  });

  it("安装中：正在启动安装程序，按钮「重启并切换」转圈", () => {
    const view = updateCardView(withSwitch({ kind: "installing", update: BETA5 }), CTX);
    expect([...line(view), view.button.loading]).toEqual(["正在启动安装程序…", null, "重启并切换", "install", true]);
  });

  it("切换包没有退出时安装：状态机给出这一格是违约，报错", () => {
    expect(() => updateCardView(withSwitch({ kind: "install_on_exit", update: BETA5 }), CTX)).toThrow("切换包只能立即安装");
  });

  it("同一个版本不是切换目标时照普通更新写：区分只看 update.switch", () => {
    const plain = { ...BETA5, switch: false };
    expect(updateCardView(withSwitch({ kind: "available", update: plain }), CTX).title).toBe("有新版本 1.0.0-beta.5");
    expect(updateCardView(withSwitch({ kind: "ready", update: plain }), CTX).title).toBe("1.0.0-beta.5 已下载，等待安装");
  });
});

describe("「立即切换到…」那一行", () => {
  const ROW: SwitchRowContext = { online: true, judging: false };
  const rowOf = (phase: UpdaterPhase, judgment: SwitchJudgmentDto | null, ctx: SwitchRowContext = ROW) => switchRowView(state(phase, waitingFor(judgment), DEV60), ctx);
  /** 标题、说明、按钮文字、动作与不可用的原因。 */
  const brief = (view: SwitchRowView | null) => {
    if (view === null) throw new Error("这一行应当出现");
    return [view.title, view.description, view.button.label, view.button.action, view.button.disabledReason];
  };
  const IDLE: UpdaterPhase = { kind: "idle" };
  const PLAIN: UpdateInfo = { ...BETA5, version: "1.0.0", channel: "stable", switch: false };

  describe("何时出现", () => {
    it("等待中、有判定且不是已追上：未检查、检查中、已是最新、检查失败与切换的各个阶段都出现", () => {
      const phases: UpdaterPhase[] = [
        IDLE,
        { kind: "checking" },
        { kind: "up_to_date", checkedAt: NOW },
        { kind: "check_failed", message: "x", network: null, staleChannel: null },
        { kind: "available", update: BETA5 },
        { kind: "downloading", update: BETA5, taskId: "s", bytes: 0, totalBytes: null, source: null },
        { kind: "download_failed", update: BETA5, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: "below_floor" },
        { kind: "ready", update: BETA5 },
        { kind: "installing", update: BETA5 },
      ];
      for (const phase of phases) expect(rowOf(phase, judged("ready"))?.title).toBe("立即切换到测试版");
    });

    it("有普通更新时收起：直接更新就会换过去，两个入口不说两件事", () => {
      const phases: UpdaterPhase[] = [
        { kind: "available", update: PLAIN },
        { kind: "downloading", update: PLAIN, taskId: "t", bytes: 0, totalBytes: null, source: null },
        { kind: "download_failed", update: PLAIN, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: null },
        { kind: "download_failed", update: PLAIN, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" },
        { kind: "ready", update: PLAIN },
        { kind: "install_on_exit", update: PLAIN },
        { kind: "installing", update: PLAIN },
      ];
      for (const phase of phases) expect(rowOf(phase, judged("ready"))).toBeNull();
    });

    it("目标通道已追上、后端没给判定、偏好不比包的通道慢、不支持自更新时都没有这一行", () => {
      expect(rowOf(IDLE, judged("caught_up"))).toBeNull();
      expect(rowOf(IDLE, null)).toBeNull();
      for (const relation of ["same", "following"] as const) {
        expect(switchRowView(state(IDLE, { ...DEV_WAITS_BETA, relation, switch: judged("ready") }, DEV60), ROW)).toBeNull();
      }
      expect(switchRowView(state({ kind: "unsupported", reason: "missing_pubkey" }, waitingFor(judged("ready")), DEV60), ROW)).toBeNull();
    });
  });

  describe("各判定的说明与按钮（未检查时）", () => {
    const SLOT = ["切换到测试版…", "更改为预览版"];

    it("可以切换：说明写目标版本比当前安装的旧、账户与游戏文件保留；按钮去检查加判定", () => {
      const view = rowOf(IDLE, judged("ready"));
      expect(brief(view)).toEqual(["立即切换到测试版", "将安装测试版 1.0.0-beta.5，此版本比当前安装的 1.0.0-dev.60 旧。账户与游戏文件将保留。", "切换到测试版…", "prepare", undefined]);
      expect([view?.button.slot, view?.button.loading, view?.packageChannel, view?.judgingNote]).toEqual([SLOT, false, "dev", "正在获取测试版的当前版本…"]);
    });

    it("本次会话还没取过清单：说最新版本比当前旧，按钮可点", () => {
      expect(brief(rowOf(IDLE, judged("unknown", null)))).toEqual(["立即切换到测试版", "将安装测试版的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。", "切换到测试版…", "prepare", undefined]);
    });

    it("上次取目标通道的清单失败：说没取到，按钮可点、点了再查一次", () => {
      expect(brief(rowOf(IDLE, judged("check_failed", null)))).toEqual(["立即切换到测试版", "上次检查未能获取测试版的当前版本。", "切换到测试版…", "prepare", undefined]);
    });

    it("目标通道清单回 404：测试版说暂无可切换的版本，正式版说尚未发布；按钮带原因不可用", () => {
      expect(brief(rowOf(IDLE, judged("not_published", null)))).toEqual(["立即切换到测试版", "测试版暂无可切换的版本。", "切换到测试版…", "prepare", "测试版暂无可切换的版本"]);
      const betaWaitsStable: UpdaterChannels = { package_channel: "beta", preference: "stable", relation: "waiting", channel_heads: [], refused: [], switch: judged("not_published", null, "stable") };
      const stable = switchRowView(state(IDLE, betaWaitsStable, "1.0.0-beta.3"), ROW);
      expect(brief(stable)).toEqual(["立即切换到正式版", "正式版尚未发布，发布后才能切换。", "切换到正式版…", "prepare", "正式版尚未发布"]);
      expect(stable?.button.slot).toEqual(["切换到正式版…", "更改为测试版"]);
    });

    it("低于出厂底线或见过的版本：中性地说更新源尚未同步，按钮带原因不可用", () => {
      expect(brief(rowOf(IDLE, judged("below_floor", "1.0.0-beta.3")))).toEqual(["立即切换到测试版", "测试版的更新源尚未同步。请稍后重试。", "切换到测试版…", "prepare", "更新源尚未同步"]);
    });

    it("目标版本不支持直接切换：写出那一版，按钮带原因不可用", () => {
      expect(brief(rowOf(IDLE, judged("target_unsupported", "1.0.0-beta.2")))).toEqual([
        "立即切换到测试版",
        "测试版当前的 1.0.0-beta.2 不支持直接切换，需要等待测试版发布下一个版本。",
        "切换到测试版…",
        "prepare",
        "此版本不支持直接切换",
      ]);
    });

    it("读不了本机数据：说明给出改回包的通道的出路，按钮换成「更改为预览版」、直接改回，没有原因", () => {
      const view = rowOf(IDLE, judged("data_too_new"));
      expect(brief(view)).toEqual([
        "立即切换到测试版",
        "测试版 1.0.0-beta.5 无法读取本机数据，当前无法切换。如需继续接收更新，可将更新通道更改为预览版。",
        "更改为预览版",
        "change_back",
        undefined,
      ]);
      expect([view?.button.slot, view?.packageChannel]).toEqual([SLOT, "dev"]);
    });

    it("要写版本的判定却没给版本：后端违约，报错", () => {
      for (const stateOf of ["ready", "target_unsupported", "data_too_new"] as const) {
        expect(() => rowOf(IDLE, judged(stateOf, null))).toThrow("却没给出");
      }
    });
  });

  describe("只改按钮、不改说明的几种情形", () => {
    it("断网：能去判定的几种不可用、原因是联网后才能使用；判定本身挡住的仍说自己的原因；改回包的通道不要联网，照常可点", () => {
      const offline = { ...ROW, online: false };
      for (const stateOf of ["ready", "unknown", "check_failed"] as const) {
        const view = rowOf(IDLE, judged(stateOf));
        const cut = rowOf(IDLE, judged(stateOf), offline);
        expect([cut?.description, cut?.button.action, cut?.button.disabledReason]).toEqual([view?.description, "prepare", "联网后才能使用"]);
      }
      expect(rowOf(IDLE, judged("below_floor"), offline)?.button.disabledReason).toBe("更新源尚未同步");
      expect(rowOf(IDLE, judged("not_published", null), offline)?.button.disabledReason).toBe("测试版暂无可切换的版本");
      const back = rowOf(IDLE, judged("data_too_new"), offline);
      expect([back?.button.action, back?.button.disabledReason]).toEqual(["change_back", undefined]);
    });

    it("别处发起的检查进行中：不可用，原因是检查完成后才能切换；断网同时成立时先说检查中", () => {
      const checking: UpdaterPhase = { kind: "checking" };
      expect(rowOf(checking, judged("ready"))?.button.disabledReason).toBe("正在检查更新，完成后才能切换");
      expect(rowOf(checking, judged("unknown", null), { online: false, judging: false })?.button.disabledReason).toBe("正在检查更新，完成后才能切换");
      expect(rowOf(checking, judged("below_floor"))?.button.disabledReason).toBe("更新源尚未同步");
      expect(rowOf(checking, judged("data_too_new"))?.button.action).toBe("change_back");
    });

    it("这一行自己发起的判定进行中：按钮转圈、不带原因，说明不变", () => {
      const view = rowOf({ kind: "checking" }, judged("unknown", null), { online: true, judging: true });
      expect([view?.description, view?.button.label, view?.button.action, view?.button.loading, view?.button.disabledReason]).toEqual([
        "将安装测试版的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。",
        "切换到测试版…",
        "prepare",
        true,
        undefined,
      ]);
    });

    it("切换的各个阶段里：按钮一律打开更新面板，断网、判定为读不了本机数据时也一样", () => {
      for (const phase of [
        { kind: "available", update: BETA5 },
        { kind: "downloading", update: BETA5, taskId: "s", bytes: 0, totalBytes: null, source: null },
        { kind: "download_failed", update: BETA5, reason: "x", signature: false, network: null, sourcesTried: 1, refusal: "data_too_new" },
        { kind: "ready", update: BETA5 },
      ] satisfies UpdaterPhase[]) {
        for (const judgment of [judged("ready"), judged("data_too_new")]) {
          const view = rowOf(phase, judgment, { online: false, judging: false });
          expect([view?.button.label, view?.button.action, view?.button.loading, view?.button.disabledReason]).toEqual(["切换到测试版…", "open_panel", false, undefined]);
        }
      }
    });
  });
});
