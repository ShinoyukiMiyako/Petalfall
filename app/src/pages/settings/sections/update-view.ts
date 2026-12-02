// 关于页更新卡在各阶段的呈现：主句、次句、唯一的按钮，更新通道选项块的取值与改通道前要不要确认，
// 以及等待中「立即切换到…」那一行的说明与按钮。纯函数，便于逐状态核对。

import { formatBytes, formatDate, formatRelative, percent } from "../../../domain/format";
import { downloadFailureCopy, refusalReasonCopy, sourceSwitchedCopy, UPDATE_COPY, updateChannelLabel } from "../../../copy/updater";
import {
  downloadFraction,
  isSwitchPhase,
  phaseUpdate,
  supportedChannels,
  type DownloadRefusal,
  type SupportedChannels,
  type UpdateInfo,
  type UpdaterChannels,
  type UpdaterPhase,
  type UpdaterState,
} from "../../../state/updater/machine";

/** 后端的通道名（dev、beta、stable）。 */
export type ChannelId = NonNullable<UpdaterChannels["package_channel"]>;

/** 等待时后端给的立即切换判定。 */
type SwitchJudgmentDto = NonNullable<UpdaterChannels["switch"]>;

/** 选项块从快到慢排：预览版、测试版、正式版。 */
export const CHANNEL_ORDER: readonly ChannelId[] = ["dev", "beta", "stable"];

export type CardAction = "check" | "open_panel" | "install";

export interface CardButton {
  label: string;
  variant: "primary" | "secondary";
  action: CardAction;
  loading: boolean;
  /** 硬禁用（不支持更新的环境）。 */
  disabled: boolean;
  /** 带原因的禁用：悬停与聚焦显示原因。 */
  disabledReason: string | undefined;
  /** 文案槽的候选（LabelSlot）：同一组里换阶段时按钮按最宽的那条定宽；检查一组带图标，不进槽，为 null。 */
  slot: readonly string[] | null;
}

/**
 * 打开面板与安装这一组按钮可能写的文案。按钮在状态行里靠右，「查看进度」在下载完成时换成「重启并安装」、已下好与退出时安装
 * 之间来回换时，按钮不定宽的话左缘一帧跳开一个字宽，主句一栏跟着变窄。切换目标的几个阶段也在这一组：出现普通更新时
 * 切换阶段直接让位成「有新版本」，两组分开定宽的话那一刻同样会跳。检查一组（检查更新、重试）前面带刷新图标，与这一组
 * 宽度本来就对不齐，不放进来。
 */
const PANEL_BUTTON_LABELS: readonly string[] = [
  UPDATE_COPY.view,
  UPDATE_COPY.viewProgress,
  UPDATE_COPY.restartInstall,
  UPDATE_COPY.installNow,
  UPDATE_COPY.switchView,
  UPDATE_COPY.restartSwitch,
];

/**
 * 下载中主句里的百分数。进度事件约 100 ms 一条，照原样拼进主句一秒跳十次字，所以状态行不直接画 view.title，
 * 而是在 before 与 after 之间摆与进度条同一条平滑的百分数节点（ui/SmoothPercent）。
 */
export interface CardPercent {
  /** 0-1，上报的原值。 */
  value: number;
  /** 平滑的分段：换任务或换源都从新值起算。换源后字节从 0 重新报起，同一段里只进不退会让百分数停在上一个源下到的位置。 */
  track: string;
  before: string;
  after: string;
}

/** 下载中的次句素材：已下大小要按显示节拍换字，由渲染它的组件节流后交给 downloadSub 拼成句子。 */
export interface CardProgress {
  bytes: number;
  totalBytes: number | null;
  /** 换过源时跟在字节后面的一句；还在第一个源时为 null。 */
  switched: string | null;
  /** 主句里的百分数；总量未知时为 null，主句只写版本。 */
  percent: CardPercent | null;
}

export interface CardView {
  title: string;
  /** 有新版本时主句用强调色。 */
  accent: boolean;
  /** 次句；下载中为 null，次句改由 progress 给出。 */
  sub: string | null;
  /** 次句是错误原文：可选中复制。 */
  subIsError: boolean;
  /** 次句是中文说法时另放一行的错误原文，同样可选中复制。 */
  raw: string | null;
  /** 下载中的次句素材；其余阶段为 null。 */
  progress: CardProgress | null;
  button: CardButton;
}

export interface CardContext {
  checkUpdates: boolean;
  skippedVersion: string | null;
  now: number;
  online: boolean;
  /** 有游戏会话在准备或运行：安装会关闭启动器，期间不允许。 */
  gameRunning: boolean;
}

function button(label: string, variant: CardButton["variant"], action: CardAction, extra: Partial<Omit<CardButton, "label" | "variant" | "action" | "slot">> = {}): CardButton {
  return { label, variant, action, loading: false, disabled: false, disabledReason: undefined, slot: action === "check" ? null : PANEL_BUTTON_LABELS, ...extra };
}

/** 支持自更新时更新卡要的通道信息：核对过的包的通道、偏好与关系，加上各通道最近一次的结果、被拒的版本与立即切换的判定。 */
interface KnownChannels extends SupportedChannels {
  heads: UpdaterChannels["channel_heads"];
  refused: UpdaterChannels["refused"];
  judgment: UpdaterChannels["switch"];
}

/** 支持自更新的阶段才调：那时更新信息已经到了，包的通道只在不支持时为空，空了是后端违约。 */
function knownChannels(state: UpdaterState): KnownChannels {
  const { channels } = state;
  if (channels === null) throw new Error("更新信息到达之前不该渲染更新卡");
  return { ...supportedChannels(channels), heads: channels.channel_heads, refused: channels.refused, judgment: channels.switch };
}

/** 版本的核心号：去掉第一个「-」及之后的部分，1.1.0-dev.61 的核心号是 1.1.0。 */
export function versionCore(version: string): string {
  const dash = version.indexOf("-");
  return dash < 0 ? version : version.slice(0, dash);
}

/**
 * 没有可装版本时（未检查、已是最新）按通道换的说法；都不命中时为 null，照旧写。同时命中时取靠前的：
 * 偏好是正式版而它还没发布；本次会话拒过普通更新（只在已是最新时，取最后一条）；偏好比包的通道慢、暂无可升级版本。
 * 被拒排在等待前面：等待中被拒的若正是等着的那一版，「需要等待」那句已经不成立。
 * checkedAgo 是已是最新时的「上次检查：x 分钟前」，接在次句后面；未检查时为 null。
 */
function channelQuietLine(state: UpdaterState, version: string, checkedAgo: string | null): { title: string; sub: string } | null {
  const ch = knownChannels(state);
  const withChecked = (sub: string) => (checkedAgo === null ? sub : `${sub} · ${checkedAgo}`);
  if (ch.preference === "stable" && ch.heads.some((head) => head.channel === "stable" && head.state === "not_published")) {
    return { title: UPDATE_COPY.notPublished, sub: withChecked(UPDATE_COPY.notPublishedSub) };
  }
  // 被拒只在已是最新时说；换通道被拒的版本由换过去那一路自己说，不进状态行
  if (checkedAgo !== null) {
    const refused = ch.refused.filter((entry) => entry.intent === "update").at(-1);
    if (refused !== undefined) return { title: UPDATE_COPY.nothingInstallable, sub: withChecked(refusalReasonCopy(refused)) };
  }
  if (ch.relation === "waiting") {
    return { title: UPDATE_COPY.waiting(ch.preference), sub: withChecked(UPDATE_COPY.waitingSub(versionCore(version), ch.packageChannel)) };
  }
  return null;
}

/** 更新通道选项块要的取值；不支持自更新时为 null，整块不显示（状态行已说明原因）。 */
export interface ChannelChoice {
  /** 勾选的那一项：后端给的生效值，没选过或存的值认不出时就是包的通道，界面不自己推。 */
  preference: ChannelId;
  /** 标「当前安装」的那一项。 */
  packageChannel: ChannelId;
  /** 安装中整组不可用：窗口马上就关。 */
  locked: boolean;
}

export function channelChoice(state: UpdaterState): ChannelChoice | null {
  if (state.phase.kind === "unsupported") return null;
  const ch = knownChannels(state);
  return { preference: ch.preference, packageChannel: ch.packageChannel, locked: state.phase.kind === "installing" };
}

/** 改通道会丢掉的东西：正在下载的那一版，或已下好（含设了退出时安装）的那一版。 */
export interface ChannelChangeCost {
  /** 确认框正文里写的版本：切换包写成「通道 版本」，普通更新只写版本。 */
  version: string;
  downloading: boolean;
}

/** 切换包比当前旧、又属于另一条线：只写版本号会被读成一次普通更新，所以带上它所属的通道。 */
function costVersion(update: UpdateInfo): string {
  return update.switch ? `${updateChannelLabel(update.channel)} ${update.version}` : update.version;
}

/** 改通道前要不要先确认：下载中与已下好时后端会丢掉那个包，其余阶段直接写入。 */
export function channelChangeCost(phase: UpdaterPhase): ChannelChangeCost | null {
  switch (phase.kind) {
    case "downloading":
      return { version: costVersion(phase.update), downloading: true };
    case "ready":
    case "install_on_exit":
      return { version: costVersion(phase.update), downloading: false };
    default:
      return null;
  }
}

/** 「立即切换到…」那一行按钮的动作：检查加判定、把偏好改回包的通道、打开更新面板。 */
export type SwitchRowAction = "prepare" | "change_back" | "open_panel";

export interface SwitchRowButton {
  label: string;
  /** 「切换到…」与「更改为…」叠在文案槽里，两者互换时按钮宽度不变。 */
  slot: readonly string[];
  action: SwitchRowAction;
  /** 这一行自己发起的判定还没回来。 */
  loading: boolean;
  /** 不可用的原因（悬停与聚焦显示）；可用时为 undefined。判定常在点了之后才到，不用原生禁用，焦点不丢回 body。 */
  disabledReason: string | undefined;
}

export interface SwitchRowView {
  title: string;
  description: string;
  /** 判定进行中读屏念的一句。 */
  judgingNote: string;
  /** 「更改为…」写入的通道：包的通道。 */
  packageChannel: ChannelId;
  button: SwitchRowButton;
}

export interface SwitchRowContext {
  online: boolean;
  /** 这一行发起的判定还没回来。 */
  judging: boolean;
}

/** 判定里的版本：ready、target_unsupported、data_too_new 都由后端给出版本，缺了是后端违约。 */
function judgedVersion(judgment: SwitchJudgmentDto): string {
  if (judgment.version === null) throw new Error(`立即切换的判定为 ${judgment.state}，却没给出${judgment.target_channel}的版本`);
  return judgment.version;
}

function switchRowDescription(judgment: SwitchJudgmentDto, current: string, packageChannel: ChannelId): string {
  const target = judgment.target_channel;
  const desc = UPDATE_COPY.switchRowDesc;
  switch (judgment.state) {
    case "ready":
      return desc.ready(target, judgedVersion(judgment), current);
    case "unknown":
      return desc.unknown(target);
    case "check_failed":
      return desc.checkFailed(target);
    case "not_published":
      return target === "stable" ? desc.notPublishedStable : desc.notPublished(target);
    case "below_floor":
      return desc.belowFloor(target);
    case "target_unsupported":
      return desc.targetUnsupported(target, judgedVersion(judgment));
    case "data_too_new":
      return desc.dataTooNew(target, judgedVersion(judgment), packageChannel);
    case "caught_up":
      throw new Error("目标通道已追上时这一行收起，不该求说明");
  }
}

/** 判定本身就挡住切换时的原因：这几种在联网、检查完之后仍然切换不了，原因排在断网与检查中之前。 */
function judgmentBlock(judgment: SwitchJudgmentDto): string | undefined {
  const reason = UPDATE_COPY.switchRowReason;
  switch (judgment.state) {
    case "not_published":
      return judgment.target_channel === "stable" ? reason.notPublishedStable : reason.notPublished(judgment.target_channel);
    case "below_floor":
      return reason.belowFloor;
    case "target_unsupported":
      return reason.targetUnsupported;
    default:
      return undefined;
  }
}

/**
 * 等待中「立即切换到…」那一行；不出现时为 null。出现条件：偏好比包的通道慢、后端给了判定且目标通道还没追上来，
 * 并且当前阶段没有普通更新（有的话直接更新就会换过去，这一行收起，免得两个入口说两件事）。
 *
 * 按钮：这一行发起的判定进行中转圈；切换的各个阶段里打开更新面板；读不了本机数据时唯一有用的是把偏好改回包的通道
 * （设置本地偏好，不要联网，也不等检查）；其余按判定、别处的检查、断网依次给不可用的原因，都没有时去检查加判定。
 */
export function switchRowView(state: UpdaterState, ctx: SwitchRowContext): SwitchRowView | null {
  const { phase } = state;
  if (phase.kind === "unsupported") return null;
  const ch = knownChannels(state);
  const { judgment } = ch;
  if (ch.relation !== "waiting" || judgment === null || judgment.state === "caught_up") return null;
  const update = phaseUpdate(phase);
  if (update !== null && !update.switch) return null;
  if (state.currentVersion === null) throw new Error("更新信息到达之前不该渲染更新卡");

  const target = judgment.target_channel;
  const switchLabel = UPDATE_COPY.switchAction(target);
  const changeBackLabel = UPDATE_COPY.switchChangeBack(ch.packageChannel);
  const slot = [switchLabel, changeBackLabel];
  const button = (label: string, action: SwitchRowAction, extra: Partial<Pick<SwitchRowButton, "loading" | "disabledReason">> = {}): SwitchRowButton => ({
    label,
    slot,
    action,
    loading: false,
    disabledReason: undefined,
    ...extra,
  });

  let btn: SwitchRowButton;
  if (ctx.judging) {
    btn = button(switchLabel, "prepare", { loading: true });
  } else if (isSwitchPhase(phase)) {
    btn = button(switchLabel, "open_panel");
  } else if (judgment.state === "data_too_new") {
    btn = button(changeBackLabel, "change_back");
  } else {
    const blocked = judgmentBlock(judgment);
    let disabledReason: string | undefined;
    if (blocked !== undefined) disabledReason = blocked;
    else if (phase.kind === "checking") disabledReason = UPDATE_COPY.switchRowReason.checking;
    else if (!ctx.online) disabledReason = UPDATE_COPY.offlineReason;
    btn = button(switchLabel, "prepare", { disabledReason });
  }

  return {
    title: UPDATE_COPY.switchRowTitle(target),
    description: switchRowDescription(judgment, state.currentVersion, ch.packageChannel),
    judgingNote: UPDATE_COPY.switchJudging(target),
    packageChannel: ch.packageChannel,
    button: btn,
  };
}

/** 切换包下好、验过签却被拒（或下载前就被拒）时状态行的次句，与面板的状态块同一句。 */
function switchRefusalCopy(refusal: DownloadRefusal, target: ChannelId): string {
  const copy = UPDATE_COPY.switchRefusal;
  switch (refusal) {
    case "data_too_new":
      return copy.data_too_new;
    case "target_unsupported":
      return copy.target_unsupported(target);
    case "below_floor":
      return copy.below_floor(target);
    case "target_changed":
      return copy.target_changed(target);
  }
}

/** 文案模板里百分数的占位：模板按它切成前后两段，中间摆平滑的百分数节点。 */
export const PERCENT_SLOT = "\u0000";

export function aroundPercent(text: string): readonly [string, string] {
  const parts = text.split(PERCENT_SLOT);
  if (parts.length !== 2) throw new Error(`下载中的主句里百分数应当恰好出现一次，实为 ${parts.length - 1} 次`);
  return [parts[0], parts[1]];
}

/** 下载中的次句：已下 / 总量（总量未知时只写已下），换过源时在后面说一句。bytes 由调用方给显示用的值。 */
export function downloadSub(progress: CardProgress): string {
  const size = progress.totalBytes === null ? formatBytes(progress.bytes) : UPDATE_COPY.progress(formatBytes(progress.bytes), formatBytes(progress.totalBytes));
  // 换源后字节从 0 重新报起，不说一句的话看着像进度倒退了
  return progress.switched === null ? size : `${size} · ${progress.switched}`;
}

type CardViewExtra = Partial<Pick<CardView, "accent" | "subIsError" | "raw" | "progress">>;

type ViewBuilder = (title: string, sub: string | null, btn: CardButton, extra?: CardViewExtra) => CardView;

type DownloadingPhase = Extract<UpdaterPhase, { kind: "downloading" }>;

/** 下载中的主句与次句素材。pctTitle 拼带百分数的主句，plain 是总量未知时只写版本的主句。普通更新与切换包共用。 */
function downloadingLine(phase: DownloadingPhase, pctTitle: (pct: string) => string, plain: string): { title: string; progress: CardProgress } {
  const fraction = downloadFraction(phase.bytes, phase.totalBytes);
  const title = fraction === null ? plain : pctTitle(percent(fraction));
  // 还没报过源就是在用第一个源，与报了第 0 个源是同一段
  const sourceIndex = phase.source === null ? 0 : phase.source.index;
  let pct: CardPercent | null = null;
  if (fraction !== null) {
    const [before, after] = aroundPercent(pctTitle(PERCENT_SLOT));
    pct = { value: fraction, track: `${phase.taskId}:${sourceIndex}`, before, after };
  }
  // 已下大小随进度事件约 100 ms 一涨，次句不在这里定稿：交给组件按显示节拍换字
  return { title, progress: { bytes: phase.bytes, totalBytes: phase.totalBytes, switched: sourceSwitchedCopy(phase.source), percent: pct } };
}

/**
 * 带切换目标的阶段的状态行。目标版本比当前旧，所以不说「有新版本」「等待安装」；按钮仍是打开面板与安装两种动作。
 * 切换包没有退出时安装（后端拒绝），状态机也不会给出这一格。
 */
function switchPhaseView(phase: UpdaterPhase, view: ViewBuilder, installReason: string | undefined): CardView {
  switch (phase.kind) {
    case "available": {
      const { channel: target, version } = phase.update;
      return view(UPDATE_COPY.switchAvailable(target, version), UPDATE_COPY.switchAvailableSub, button(UPDATE_COPY.switchView, "primary", "open_panel"), { accent: true });
    }
    case "downloading": {
      const { channel: target, version } = phase.update;
      const { title, progress } = downloadingLine(phase, (pct) => UPDATE_COPY.switchDownloadingPct(target, version, pct), UPDATE_COPY.switchDownloading(target, version));
      return view(title, null, button(UPDATE_COPY.viewProgress, "secondary", "open_panel"), { progress });
    }
    case "download_failed": {
      const { channel: target, version } = phase.update;
      const title = UPDATE_COPY.switchFailed(target, version);
      // 被拒的再下必然同样被拒，面板上只剩「关闭」；仍由面板说全，关掉面板就回到点「切换到…」之前
      if (phase.refusal !== null) return view(title, switchRefusalCopy(phase.refusal, target), button(UPDATE_COPY.switchView, "secondary", "open_panel"));
      const { summary, raw } = downloadFailureCopy(phase);
      return view(title, summary, button(UPDATE_COPY.switchView, "secondary", "open_panel"), { raw });
    }
    case "ready":
      return view(UPDATE_COPY.switchReady(phase.update.channel, phase.update.version), UPDATE_COPY.switchReadySub, button(UPDATE_COPY.restartSwitch, "primary", "install", { disabledReason: installReason }));
    case "installing":
      return view(UPDATE_COPY.installingCard, null, button(UPDATE_COPY.restartSwitch, "primary", "install", { loading: true }));
    case "install_on_exit":
      throw new Error(`切换包只能立即安装，不该处在退出时安装：${phase.update.version}`);
    default:
      throw new Error(`阶段 ${phase.kind} 不带版本，不会是切换目标`);
  }
}

export function updateCardView(state: UpdaterState, ctx: CardContext): CardView {
  const { phase } = state;
  const offline = ctx.online ? undefined : UPDATE_COPY.offlineReason;
  const check = (label: string = UPDATE_COPY.check) => button(label, "secondary", "check", { disabledReason: offline });
  const installReason = ctx.gameRunning ? UPDATE_COPY.gameRunningReason : undefined;
  const view: ViewBuilder = (title, sub, btn, extra = {}) => ({
    title,
    sub,
    button: btn,
    accent: false,
    subIsError: false,
    raw: null,
    progress: null,
    ...extra,
  });

  // 切换目标的几个阶段换一套说法：它比当前旧、属于另一条线，「有新版本」「等待安装」都说反了
  if (isSwitchPhase(phase)) return switchPhaseView(phase, view, installReason);

  switch (phase.kind) {
    case "unsupported": {
      // 后端只在不支持时给原因；不支持却没有原因属于后端违约
      if (phase.reason === null) throw new Error("updater_info 报告不支持更新却没有给出原因");
      return view(UPDATE_COPY.unsupported, UPDATE_COPY.unsupportedSub[phase.reason], button(UPDATE_COPY.check, "secondary", "check", { disabled: true }));
    }
    case "idle": {
      if (state.currentVersion === null) throw new Error("更新信息到达之前不该渲染更新卡");
      const line = channelQuietLine(state, state.currentVersion, null);
      if (line !== null) return view(line.title, line.sub, check());
      return view(UPDATE_COPY.current(state.currentVersion), ctx.checkUpdates ? UPDATE_COPY.autoOn : UPDATE_COPY.autoOff, check());
    }
    case "checking":
      return view(UPDATE_COPY.checking, null, button(UPDATE_COPY.check, "secondary", "check", { loading: true }));
    case "up_to_date": {
      if (state.currentVersion === null) throw new Error("更新信息到达之前不该渲染更新卡");
      const checkedAgo = UPDATE_COPY.checkedAgo(formatRelative(phase.checkedAt, ctx.now));
      const line = channelQuietLine(state, state.currentVersion, checkedAgo);
      if (line !== null) return view(line.title, line.sub, check());
      return view(UPDATE_COPY.upToDate, checkedAgo, check());
    }
    case "check_failed":
      // 更新源尚未同步是这台电脑记着的版本挡下的，不是后端原文能说清的失败：写中文说法，原文只进日志
      if (phase.staleChannel !== null) return view(UPDATE_COPY.sourceStale(phase.staleChannel), UPDATE_COPY.sourceStaleSub, check(UPDATE_COPY.retry));
      return view(phase.network === null ? UPDATE_COPY.checkFailed : UPDATE_COPY.networkFailed[phase.network], phase.message, check(UPDATE_COPY.retry), { subIsError: true });
    case "available": {
      const parts: string[] = [];
      // 新版本不属于包的通道时先写出它属于哪条线：装上它就离开了现在这条线，或换到了偏好的那条
      if (phase.update.channel !== knownChannels(state).packageChannel) parts.push(UPDATE_COPY.fromChannel(phase.update.channel));
      if (phase.update.date !== null) parts.push(UPDATE_COPY.publishedAt(formatDate(phase.update.date)));
      if (ctx.skippedVersion === phase.update.version) parts.push(UPDATE_COPY.skipped);
      const sub = parts.length === 0 ? null : parts.join(" · ");
      return view(UPDATE_COPY.available(phase.update.version), sub, button(UPDATE_COPY.view, "primary", "open_panel"), { accent: true });
    }
    case "download_failed": {
      // 下好、验过签却不能装：不是下载失败，也不给面板里的重试（再下必然同样被拒），按钮改为重新检查
      if (phase.refusal !== null) {
        // 普通更新只会因读不了本机数据被拒；另外几种只随切换目标，不走这一格
        if (phase.refusal !== "data_too_new") throw new Error(`普通更新的下载不会因 ${phase.refusal} 被拒：${phase.update.version}`);
        const reason = refusalReasonCopy({ version: phase.update.version, channel: phase.update.channel, reason: phase.refusal });
        return view(UPDATE_COPY.nothingInstallable, UPDATE_COPY.discarded(reason), check());
      }
      const { summary, raw } = downloadFailureCopy(phase);
      return view(UPDATE_COPY.available(phase.update.version), summary, button(UPDATE_COPY.view, "primary", "open_panel"), { accent: true, raw });
    }
    case "downloading": {
      const { version } = phase.update;
      const { title, progress } = downloadingLine(phase, (pct) => UPDATE_COPY.downloadingPct(version, pct), UPDATE_COPY.downloading(version));
      return view(title, null, button(UPDATE_COPY.viewProgress, "secondary", "open_panel"), { progress });
    }
    case "ready":
      return view(UPDATE_COPY.ready(phase.update.version), UPDATE_COPY.readySub, button(UPDATE_COPY.restartInstall, "primary", "install", { disabledReason: installReason }));
    case "install_on_exit":
      return view(UPDATE_COPY.installOnExitCard(phase.update.version), null, button(UPDATE_COPY.installNow, "secondary", "install", { disabledReason: installReason }));
    case "installing":
      return view(UPDATE_COPY.installingCard, null, button(UPDATE_COPY.restartInstall, "primary", "install", { loading: true }));
  }
}
