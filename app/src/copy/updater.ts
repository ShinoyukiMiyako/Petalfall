// 启动器更新的文案：外壳的更新面板与发现新版本的通知、设置页关于分区的更新卡共用。产品名一律经 APP_NAME 拼入。

import type { RefusalReason, UpdateChannel, UpdaterUnsupportedReason } from "../ipc/system";
import { APP_NAME } from "../lib/app-info";
import { CONFIRM_COPY, RELEASE_CHANNEL_LABEL, updateChannelLabel } from "./flows";

export { RELEASE_CHANNEL_OF, updateChannelLabel } from "./flows";

const RESTART_INSTALL = "重启并安装";

const RESTART_SWITCH = "重启并切换";

const STABLE_LABEL = RELEASE_CHANNEL_LABEL.stable;

const L = updateChannelLabel;

/** 下载、验签都成了，只是这一版读不了这台电脑上的数据。普通更新与切换目标同一句。 */
const DATA_TOO_NEW = "此版本无法读取本机数据，已丢弃，不会安装。";

/** 重启确认的正文：打包、备份这类本地任务不能说成下载。普通更新与切换同一句。 */
const restartBody = (tasks: number, downloads: number) => `仍有 ${tasks} 个${downloads === tasks ? "下载" : ""}任务。重启将中断这些任务，中断后需要重新开始。`;

export const UPDATE_COPY = {
  cardTitle: `${APP_NAME}更新`,
  autoCheck: "自动检查更新",
  autoCheckDesc: `启动${APP_NAME}时检查一次，此后每 12 小时检查一次`,
  current: (v: string) => `当前版本 ${v}`,
  autoOn: "已开启启动时自动检查",
  autoOff: "自动检查已关闭",
  check: "检查更新",
  checking: "正在检查…",
  upToDate: "已是最新版本",
  checkedAgo: (relative: string) => `上次检查：${relative}`,
  available: (v: string) => `有新版本 ${v}`,
  publishedAt: (date: string) => `发布于 ${date}`,
  skipped: "已跳过此版本",
  view: "查看更新",
  downloadingPct: (v: string, pct: string) => `正在下载 ${v} · ${pct}`,
  downloading: (v: string) => `正在下载 ${v}`,
  progress: (done: string, total: string) => `${done} / ${total}`,
  /** 换到了第 index + 1 个下载源（index 从 0 计）。只说第几个、共几个，不写源的地址与短名。 */
  sourceSwitched: (index: number, count: number) => `已切换到备用下载源（${index + 1}/${count}）`,
  viewProgress: "查看进度",
  ready: (v: string) => `${v} 已下载，等待安装`,
  readySub: `安装时${APP_NAME}将短暂关闭`,
  restartInstall: RESTART_INSTALL,
  installOnExitCard: (v: string) => `关闭${APP_NAME}时将安装 ${v}`,
  installNow: "立即安装",
  checkFailed: "检查更新失败",
  /** 网络层失败的说法：检查失败时是主句，下载失败时是原因。TLS 不通也算 connect，这时用户的网络完全可能是好的，所以只说更新服务器，不叫人去检查网络。 */
  networkFailed: {
    connect: "无法连接更新服务器",
    timeout: "更新服务器无响应",
  },
  retry: "重试",
  unsupported: "当前环境不支持自动更新",
  /**
   * 不支持的原因：调试构建不检查更新；发布构建没配签名公钥时验不了更新包，同样不检查；
   * 没要求签名带版本号时，旧版本的合法包配上更高的版本号也能通过校验，等于防不住被换成旧版本，同样不检查；
   * 配置允许装不比当前新的版本时，伪造的清单直接指向旧版本的合法包就能装上，同样不检查；
   * 版本号的预发布标识认不出发布通道时不知道该取哪份清单，后端不猜着落到正式版的清单，同样不检查。
   * 「降级」在界面上已指降级启动，这里改说「换成旧版本」。
   */
  unsupportedSub: {
    debug_build: "开发环境或调试模式下不检查更新",
    missing_pubkey: "此版本未配置更新签名公钥，无法校验更新包，因此不检查更新",
    signed_version_not_required: "此版本未要求更新包签名包含版本号，无法防止被替换为旧版本，因此不检查更新",
    downgrades_allowed: "此版本的更新配置允许安装与当前相同或更旧的版本，无法防止被替换为旧版本，因此不检查更新",
    unknown_channel: "无法从此版本的版本号识别发布通道，更新来源未知，因此不检查更新",
    pubkey_mismatch: "此版本配置的更新签名公钥与所属发布通道不匹配，无法校验更新包，因此不检查更新",
  } satisfies Readonly<Record<UpdaterUnsupportedReason, string>>,
  installingCard: "正在启动安装程序…",
  /** 上次拉起安装程序去更新，这次打开时发现它根本没起来：更新卡上的说明块。拦下它的多半是安全软件，只说可能。 */
  installerMissed: "安装程序未能启动，可能被安全软件拦截",
  installerMissedSub: (v: string) => `上次更新到 ${v} 时安装程序未能运行，更新未安装。请从发布页手动下载安装包并安装。`,
  manualDownload: "手动下载",
  manualDownloadFailed: "无法打开发布页",
  installerMissedFailed: "无法读取上次更新的结果",
  // 更新通道：选项块的小标题也是组的读屏名与写入失败通知里的名字
  channelTitle: "更新通道",
  channelDesc: "从所选通道接收更新。选择更稳定的通道时，将保留当前版本，待该通道发布更高版本后再切换。",
  /** 选项说明是静态的，不随检查结果变：选项块的高度不在眼前变化，「还没有发布」由状态行说。 */
  channelOptionDesc: {
    dev: "每次改动后即发布新版本，新内容最先推送，也最可能存在问题",
    beta: `从${RELEASE_CHANNEL_LABEL.preview}中选出经过一段时间使用的版本，更稳定，更新较慢`,
    stable: `${RELEASE_CHANNEL_LABEL.beta}中未再发现问题的版本，最稳定，更新最慢`,
  } satisfies Readonly<Record<UpdateChannel, string>>,
  /** 标在包的通道那一项上。不叫「当前通道」：会和勾选的偏好混在一起。 */
  packageChannelTag: "当前安装",
  /**
   * 下载中、已下好时改通道的确认：后端要丢掉旧通道的结果和下好的包，这是唯一会白白损失东西的情形。
   * 丢掉的只是能重新下载的安装包，所以是普通色调；正在下载时取消键写「继续下载」，免得与取消下载混淆。
   * versionChannel 是那个包为切换包时它所属的通道：它比当前旧、又属于另一条线，只写版本号会被读成一次普通更新，
   * 所以写成「已下载的测试版 1.0.0-beta.5」，通道名紧跟「的」；普通更新为 null，只写版本号。
   */
  channelConfirm: (channel: UpdateChannel, version: string, downloading: boolean, versionChannel: UpdateChannel | null) => {
    const what = versionChannel === null ? ` ${version} ` : `${updateChannelLabel(versionChannel)} ${version} `;
    return {
      title: `将更新通道更改为${updateChannelLabel(channel)}？`,
      body: downloading
        ? `正在下载的${what}将被取消。更改后按${updateChannelLabel(channel)}检查更新。`
        : `已下载的${what}将被丢弃。更改后按${updateChannelLabel(channel)}检查更新。`,
      confirmLabel: `更改为${updateChannelLabel(channel)}`,
      cancelLabel: downloading ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.cancel,
    };
  },
  /** 偏好是正式版而正式版还没有发布时的状态行。 */
  notPublished: `${STABLE_LABEL}尚未发布`,
  notPublishedSub: "发布前不会收到任何更新",
  /** 偏好通道比包的通道慢、还没有接得上的版本时的状态行。要等的正式版号就是当前版本的核心号。 */
  waiting: (preference: UpdateChannel) => `${updateChannelLabel(preference)}暂无可升级版本`,
  /** 等待期间只问偏好通道和更慢的通道，包的通道上的修复到不了这台电脑：这是选更慢通道的代价，当场写明。 */
  waitingSub: (core: string, packageChannel: UpdateChannel) => `需要等待${STABLE_LABEL} ${core} 发布，在此之前不会收到${updateChannelLabel(packageChannel)}的更新`,
  /** 偏好通道给出的版本全都旧于这台电脑见过的：界面分不清是缓存、换源还是回放，用中性的说法。 */
  sourceStale: (channel: UpdateChannel) => `${updateChannelLabel(channel)}的更新源尚未同步`,
  sourceStaleSub: "该更新源返回的版本比本机此前获取的版本旧。请稍后重试",
  /** 新版本不属于包的通道时，状态行次句开头写出它属于哪条线。 */
  fromChannel: (channel: UpdateChannel) => `属于${updateChannelLabel(channel)}`,
  /** 下好、验过签却不能装的版本：状态行主句。原因见 refusalReasonCopy。 */
  nothingInstallable: "暂无可安装的新版本",
  /** 刚下好就被拒的那一版：原因后面接这一句。 */
  discarded: (reason: string) => `${reason}，已丢弃`,
  // 更新面板
  panelTitle: (v: string) => `更新到 ${v}`,
  panelSubtitle: (current: string, date: string | null) => (date === null ? `当前 ${current}` : `当前 ${current} · 发布于 ${date}`),
  notesTitle: "更新内容",
  notesEmpty: "此版本未附更新说明",
  installNote: `安装时${APP_NAME}将短暂关闭，安装完成后自动重新打开。`,
  skip: "跳过此版本",
  later: "稍后",
  download: "下载更新",
  background: "后台下载",
  cancelDownload: "取消下载",
  readyNote: "新版本已下载。",
  gameRunning: `游戏正在运行。安装将关闭${APP_NAME}，游戏日志与崩溃诊断将中断。请结束游戏后再安装。`,
  gameRunningReason: "游戏正在运行，请结束游戏后再安装",
  installOnExit: "退出时安装",
  installOnExitNote: (v: string) => `关闭${APP_NAME}时将自动安装 ${v}。`,
  switchToNow: "改为立即安装",
  close: "关闭",
  installing: "正在启动安装程序…",
  downloadFailed: "下载失败",
  downloadFailedBecause: (reason: string) => `下载失败：${reason}`,
  /**
   * 试过多个下载源、全都败在网络层：后端只在全是超时时报 timeout，有一个连不上就报 connect。
   * 所以 connect 时其余源可能是超时（连上过、甚至传过一段数据），这一句不能说死都连不上。
   */
  allSourcesFailed: {
    connect: "所有下载源均无法连接或无响应",
    timeout: "所有下载源均无响应",
  },
  sourcesFailed: (tried: number) => `${tried} 个下载源均未能完成下载`,
  signatureInvalid: "更新包签名校验未通过，已丢弃，不会安装",
  /**
   * 下载、验签都成了，只是这一版读不了这台电脑上的数据：面板的说明块。不沿用「下载失败：……」，下载是成功的；
   * 也不给重试，再下必然同样被拒。
   */
  dataTooNew: DATA_TOO_NEW,
  /** 面板里的通道说明行，见 updateChannelNote：装上就换到了新版本所属的、也是偏好的那条线。 */
  channelNoteSwitches: (channel: UpdateChannel) => `此版本属于${updateChannelLabel(channel)}，安装后将切换到${updateChannelLabel(channel)}。`,
  /** 面板里的通道说明行：偏好更快的人收到了更慢的线上更新的版本，装上以后仍按偏好收更新。 */
  channelNoteKeeps: (channel: UpdateChannel, preference: UpdateChannel) => `此版本属于${updateChannelLabel(channel)}，安装后仍接收${updateChannelLabel(preference)}的更新。`,
  /** 包被丢弃（签名不符、读不了数据）时替掉 channelNoteSwitches 的那一行：说明块写着不会安装，这一行不能再说「装上以后」。 */
  channelNoteSwitchesDiscarded: (channel: UpdateChannel) => `此版本属于${updateChannelLabel(channel)}，未安装，尚未切换到${updateChannelLabel(channel)}。`,
  /** 包被丢弃时替掉 channelNoteKeeps 的那一行。 */
  channelNoteKeepsDiscarded: (channel: UpdateChannel, preference: UpdateChannel) => `此版本属于${updateChannelLabel(channel)}，未安装，仍接收${updateChannelLabel(preference)}的更新。`,
  /** 打包、备份这类本地任务不能说成下载：与关窗确认同一口径，有下载时取消键才写「继续下载」。 */
  restartConfirm: (tasks: number, downloads: number) => ({
    title: "重启并安装更新？",
    body: restartBody(tasks, downloads),
    confirmLabel: RESTART_INSTALL,
    cancelLabel: downloads > 0 ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.cancel,
  }),
  // 失败通知标题
  installFailed: "无法安装更新",
  installOnExitFailed: "无法设为退出时安装",
  cancelFailed: "无法取消下载",
  skipFailed: "无法跳过此版本",
  downloadStartFailed: "无法开始下载更新",
  checkStartFailed: "无法检查更新",
  openPanelFailed: "无法打开更新面板",
  offlineReason: "联网后才能使用",
  // 立即切换到更慢的通道：设置卡里「立即切换到…」那一行。目标版本比当前旧，说明里写清，并写明账户与游戏文件保留；
  // 不写设置保留：旧版本保存实例设置时会丢掉不认识的字段，这一层后果放在面板里说全
  switchRowTitle: (target: UpdateChannel) => `立即切换到${L(target)}`,
  switchAction: (target: UpdateChannel) => `切换到${L(target)}…`,
  /** data_too_new 时那一行唯一有用的动作：把偏好改回包的通道。 */
  switchChangeBack: (pkg: UpdateChannel) => `更改为${L(pkg)}`,
  /** 点了「切换到…」、判定还没回来时读屏念的一句。 */
  switchJudging: (target: UpdateChannel) => `正在获取${L(target)}的当前版本…`,
  /** 那一行的说明，按判定状态取。 */
  switchRowDesc: {
    ready: (target: UpdateChannel, v: string, current: string) => `将安装${L(target)} ${v}，此版本比当前安装的 ${current} 旧。账户与游戏文件将保留。`,
    unknown: (target: UpdateChannel) => `将安装${L(target)}的最新版本，该版本比当前安装的版本旧。账户与游戏文件将保留。`,
    checkFailed: (target: UpdateChannel) => `上次检查未能获取${L(target)}的当前版本。`,
    notPublishedStable: `${STABLE_LABEL}尚未发布，发布后才能切换。`,
    /** 目标通道的清单暂时回 404（撤下坏版本期间）。 */
    notPublished: (target: UpdateChannel) => `${L(target)}暂无可切换的版本。`,
    /** 出厂底线或见过的版本高于清单：多半是更新源还没推上新清单，用中性的说法。 */
    belowFloor: (target: UpdateChannel) => `${L(target)}的更新源尚未同步。请稍后重试。`,
    targetUnsupported: (target: UpdateChannel, v: string) => `${L(target)}当前的 ${v} 不支持直接切换，需要等待${L(target)}发布下一个版本。`,
    dataTooNew: (target: UpdateChannel, v: string, pkg: UpdateChannel) => `${L(target)} ${v} 无法读取本机数据，当前无法切换。如需继续接收更新，可将更新通道更改为${L(pkg)}。`,
  },
  /** 那一行的按钮不可用时的原因。 */
  switchRowReason: {
    notPublishedStable: `${STABLE_LABEL}尚未发布`,
    notPublished: (target: UpdateChannel) => `${L(target)}暂无可切换的版本`,
    belowFloor: "更新源尚未同步",
    targetUnsupported: "此版本不支持直接切换",
    /** 别处发起的检查进行中。 */
    checking: "正在检查更新，完成后才能切换",
  },
  // 立即切换的状态行
  switchAvailable: (target: UpdateChannel, v: string) => `可切换到${L(target)} ${v}`,
  switchAvailableSub: "此版本比当前安装的版本旧",
  switchView: "查看",
  switchDownloadingPct: (target: UpdateChannel, v: string, pct: string) => `正在下载${L(target)} ${v} · ${pct}`,
  switchDownloading: (target: UpdateChannel, v: string) => `正在下载${L(target)} ${v}`,
  switchFailed: (target: UpdateChannel, v: string) => `未能切换到${L(target)} ${v}`,
  switchReady: (target: UpdateChannel, v: string) => `${L(target)} ${v} 已下载，等待切换`,
  switchReadySub: `切换时${APP_NAME}将短暂关闭`,
  restartSwitch: RESTART_SWITCH,
  // 更新面板（切换版）
  switchPanelTitle: (target: UpdateChannel, v: string) => `切换到${L(target)} ${v}`,
  switchPanelSubtitle: (pkg: UpdateChannel, current: string, date: string | null) => (date === null ? `当前为${L(pkg)} ${current}` : `当前为${L(pkg)} ${current} · 发布于 ${date}`),
  switchNotesTitle: "此版本的说明",
  /** 面板里常驻的后果说明。 */
  switchConsequence: (pkg: UpdateChannel, target: UpdateChannel) =>
    `此版本比当前安装的版本旧。切换后，${L(pkg)}中新增、${L(target)}尚未包含的功能将不可用。${L(pkg)}中新增的设置项，在${L(target)}中更改设置后可能重置为默认值。账户与游戏文件将保留。`,
  switchInstallNote: `切换时${APP_NAME}将短暂关闭，完成后自动重新打开。`,
  switchDownload: "下载此版本",
  switchReadyNote: "此版本已下载。",
  /** ready 时面板左下：只丢已下载的切换包，不改偏好，所以不确认。 */
  cancelSwitch: "取消切换",
  cancelSwitchFailed: "无法取消切换",
  /** 切换包下载被拒时的状态块，按 refusal 取；都不给重试。 */
  switchRefusal: {
    data_too_new: DATA_TOO_NEW,
    target_unsupported: (target: UpdateChannel) => `此版本不支持直接切换，已丢弃，不会安装。需要等待${L(target)}发布下一个版本。`,
    below_floor: (target: UpdateChannel) => `${L(target)}的更新源尚未同步，未下载。请稍后重试。`,
    target_changed: (target: UpdateChannel) => `${L(target)}的版本已变化，未下载。请关闭此面板，重新查看可切换的版本。`,
  },
  /** 切换包的重启确认，正文与取消键的规则同 restartConfirm。 */
  switchRestartConfirm: (target: UpdateChannel, tasks: number, downloads: number) => ({
    title: `重启并切换到${L(target)}？`,
    body: restartBody(tasks, downloads),
    confirmLabel: RESTART_SWITCH,
    cancelLabel: downloads > 0 ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.cancel,
  }),
  /** 切换包的安装程序没能拉起时的通知标题。 */
  switchInstallFailed: (target: UpdateChannel) => `无法切换到${L(target)}`,
} as const;

interface DownloadFailure {
  reason: string;
  signature: boolean;
  network: keyof typeof UPDATE_COPY.networkFailed | null;
  /** 试过的下载源个数，至少为 1。 */
  sourcesTried: number;
}

/**
 * 下载失败的写法，更新卡与更新面板共用。summary 是中文说法；raw 是另放、可选中的后端原文，
 * 它多半是插件的英文，不拼进中文句子；试过多个源时它逐行写着各源的原文。签名不符时包已丢弃，原因是固定说法，没有要另放的。
 */
export function downloadFailureCopy({ reason, signature, network, sourcesTried }: DownloadFailure): { summary: string; raw: string | null } {
  if (signature) return { summary: UPDATE_COPY.downloadFailedBecause(UPDATE_COPY.signatureInvalid), raw: null };
  if (sourcesTried > 1) {
    const because = network === null ? UPDATE_COPY.sourcesFailed(sourcesTried) : UPDATE_COPY.allSourcesFailed[network];
    return { summary: UPDATE_COPY.downloadFailedBecause(because), raw: reason };
  }
  if (network !== null) return { summary: UPDATE_COPY.downloadFailedBecause(UPDATE_COPY.networkFailed[network]), raw: reason };
  return { summary: UPDATE_COPY.downloadFailed, raw: reason };
}

/**
 * 下好、验过签却不能装，或切换目标被拒（有的根本没开始下）时的说明句，更新卡状态行的次句与更新面板的状态块共用。
 * 都不沿用「下载失败：……」的说法。后三种只随切换，target 取切换目标所属的那条线。
 */
export function downloadRefusalCopy(refusal: keyof typeof UPDATE_COPY.switchRefusal, target: UpdateChannel): string {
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

/** 下载中换过源时多说的一句；还在用第一个源（或后端还没报源）时为 null，界面不提源的事。 */
export function sourceSwitchedCopy(source: { index: number; count: number } | null): string | null {
  if (source === null || source.index === 0) return null;
  return UPDATE_COPY.sourceSwitched(source.index, source.count);
}

/** 本次会话被拒的一个版本：版本号、所属通道与原因，字段同 updater_info 的 refused 条目。 */
interface RefusedVersion {
  version: string;
  channel: UpdateChannel;
  reason: RefusalReason;
}

/**
 * 普通更新被拒的原因句，状态行的次句用它（刚下好就被拒时另接 UPDATE_COPY.discarded）。数据格式号不上界面，只写被拒的那一版。
 * target_unsupported 只随换通道出现，进不了普通更新的这句话，遇到是调用方取错了条目。
 */
export function refusalReasonCopy({ version, channel, reason }: RefusedVersion): string {
  switch (reason) {
    case "data_too_new":
      return `${version} 无法读取本机数据`;
    case "preference_unsaved":
      return `未能保存更新通道，本次暂不安装${updateChannelLabel(channel)} ${version}`;
    case "target_unsupported":
      throw new Error(`target_unsupported 只随换通道出现，普通更新的拒绝里不该有：${version}`);
  }
}

/** 一个可安装版本所属的通道，与偏好、包的通道放在一起，决定面板说明行与通知正文怎么写。 */
export interface UpdateChannels {
  /** 新版本所属的通道（UpdateDto 的 channel）。 */
  channel: UpdateChannel;
  /** 生效的偏好（updater_info 的 preference）。 */
  preference: UpdateChannel;
  /** 包的通道（updater_info 的 package_channel）。 */
  packageChannel: UpdateChannel;
}

/**
 * 更新面板里放在安装说明之前的通道说明行：新版本属于包的通道时没有这一行（与只有一条线时一样）；
 * 属于偏好通道时说装上就换过去了；属于别的线（偏好更快的人收到更慢的线上更新的版本）时说装上以后照常按偏好收更新。
 * discarded 为真（下好的包已丢弃、不会安装）时换成没有装上的说法，仍占原来那一行，正文不多出一行、也不跳。
 */
export function updateChannelNote({ channel, preference, packageChannel }: UpdateChannels, discarded: boolean): string | null {
  if (channel === packageChannel) return null;
  if (channel === preference) return discarded ? UPDATE_COPY.channelNoteSwitchesDiscarded(channel) : UPDATE_COPY.channelNoteSwitches(channel);
  return discarded ? UPDATE_COPY.channelNoteKeepsDiscarded(channel, preference) : UPDATE_COPY.channelNoteKeeps(channel, preference);
}

/** 自动检查发现新版本时的通知：每个版本只弹一次，动作打开更新面板。 */
export const UPDATE_FOUND_TOAST = {
  title: (v: string) => `${APP_NAME} ${v} 现已可用`,
  /** 新版本属于偏好通道、不属于包的通道：装上就换过去了，通知里先说清。 */
  switchesBody: (channel: UpdateChannel) => `安装后将切换到${updateChannelLabel(channel)}`,
  action: "查看",
  rememberFailed: "无法记录已提示过的版本",
} as const;

/** 发现新版本的通知正文：装上会换到偏好通道时用 switchesBody，其余不带正文，「查看」按钮自己说明去向。 */
export function updateFoundToastBody({ channel, preference, packageChannel }: UpdateChannels): string | undefined {
  return channel === preference && channel !== packageChannel ? UPDATE_FOUND_TOAST.switchesBody(channel) : undefined;
}
