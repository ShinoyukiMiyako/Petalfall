// 启动前整合包门禁弹窗正文文案的简体中文源表：需要确认的理由、变更概要，以及自托管签名整合包的拦截、确认与通知。
// 版本号、名称、路径、主机与地址都是第三方文字，调用方先经 thirdPartyPlain 或 GateThirdPartyText 过滤再传入。
// 任何一句都不暗示整合包经过审核，也不提供「信任新的签名」一类说法。

import { APP_NAME } from "../lib/app-info";

export const PACK_GATE_DETAIL_COPY = {
  /** 需要确认的理由。整合包自带文件的四条按后端的规则取，每条恰好有一处路径：弹窗把路径单独画成可悬停的一段。 */
  reason: {
    mods_dir: (path: string) => `整合包自带的 Mod 文件：${path}`,
    binary_header: (path: string) => `整合包自带的压缩包或程序：${path}`,
    code_in_pack: (path: string) => `资源包或光影中含有 Java 程序：${path}`,
    executable_ext: (path: string) => `整合包自带的可执行文件：${path}`,
    modifiedAfterPublish: "目标版本发布后内容已被更改",
    /** from、to 是「游戏版本 · 加载器」。 */
    lineChange: (from: string, to: string) => `游戏版本或加载器将改变：${from} → ${to}`,
    downgrade: "目标版本的发布时间早于当前版本",
    massDelete: (removed: number, tracked: number) => `将移除整合包记录中的 ${removed}/${tracked} 个文件，超过一半`,
    largeDownload: (size: string) => `需要下载 ${size}`,
  },
  kvMods: "Mod",
  modsSummary: (added: number, updated: number, removed: number) => `新增 ${added} · 更新 ${updated} · 移除 ${removed}`,
  kvBundled: "整合包自带文件",
  bundledChanged: (count: number) => `${count} 个已更改`,
  kvScripts: "脚本",
  scriptsChanged: (count: number) => `${count} 个已更改`,
  kvReplaced: "换回整合包版本",
  replaced: (count: number) => `${count} 个文件（原文件将移入备份）`,
  kvKept: "保留现有配置",
  kept: (count: number) => `${count} 个文件`,
  kvNotPlaced: "未放入文件",
  notPlaced: (count: number) => `${count} 个可执行文件`,
  addedMods: "新增的 Mod",
  updatedMods: "更新的 Mod",
  removedMods: "移除的 Mod",
  scriptsNote: "脚本与配置也能间接执行代码，以上检查不涵盖。",
  olderMods: (count: number) => `${count} 个 Mod 将变为旧版本。可能损坏存档，也可能无法进入服务器。`,
  /** Mod 名称后面的标签。 */
  fromPack: "整合包自带",
  /** hidden 是折叠起来没有列出的项数。 */
  showAll: (total: number, hidden: number) => `显示全部 ${total} 项（另有 ${hidden} 项）`,
  showLess: "收起",
} as const;

/** 自托管签名整合包在启动前的拦截、需要确认的变更与通知。 */
export const SIGNED_SYNC_NOTICE_COPY = {
  blockTitle: {
    signature_invalid: "清单签名验证失败",
    unknown_signer: "未获背书的签名者",
    signer_revoked: "签名密钥已被吊销",
    needs_newer_launcher: `需要更新${APP_NAME}`,
    restricted_files_disabled: "更新依赖一项下载设置",
    http_only_downloads: "下载地址不加密",
  },
  blockBody: {
    signature_invalid: "清单签名验证失败，未应用本次更新。此清单可能已被篡改，或使用了与原签名者不同的密钥签发。",
    unknown_signer: (keyId: string | null) =>
      keyId === null
        ? "清单由未获背书的新密钥签发，已拒绝本次更新。如需更换签名者，请在整合包卡中使用新链接重新订阅。"
        : `清单由未获背书的新密钥签发（密钥号 ${keyId}），已拒绝本次更新。如需更换签名者，请在整合包卡中使用新链接重新订阅。`,
    signer_revoked: "此整合包的签名密钥已被维护者吊销，已阻止同步与启动。只可取消订阅并停用整合包管理的 Mod。",
    needs_newer_launcher: (capabilities: readonly string[]) =>
      `此整合包清单需要更高版本的${APP_NAME}才能应用（要求能力：${capabilities.join("、")}）。请先更新${APP_NAME}。`,
    restricted_files_disabled: (count: number) =>
      `此整合包有 ${count} 个文件的作者不允许启动器直接下载，同步这些文件依赖「设置 · 下载」中的「自动下载受限的 CurseForge 文件」。此设置目前未开启，未应用本次更新。`,
    http_only_downloads: (path: string) =>
      `整合包清单使用 HTTPS，但文件「${path}」只提供不加密的 http 下载地址。HTTPS 订阅不会以不加密的方式下载文件，未应用本次更新。请联系服主改用 HTTPS 地址。`,
  },
  confirmTitle: "以下签名整合包变更需要确认",
  hostRole: {
    manifest: "清单主机",
    files: "文件主机",
  },
  hostEncrypted: "加密",
  hostUnencrypted: "不加密",
  hostLan: "局域网",
  unencryptedNote: "传输不加密：内容受签名保护，但网络上的其他人可看到下载了哪些文件。",
  gameChanged: (from: string, to: string) => `游戏版本或加载器将改变：${from} → ${to}`,
  askModeWithVersion: (version: string, serial: number) => `发现新版本 ${version}（序号 ${serial}），当前为每次更新前询问`,
  askModeSerialOnly: (serial: number) => `发现新版本（序号 ${serial}），当前为每次更新前询问`,
  /** 只因改选可选组而确认时的副标题，此时整合包没有新版本。 */
  groupsChangedSubtitle: "可选组的选择已更改，启动前需要确认",
  /** 同上，整合包卡上点「立即更新」时。 */
  groupsChangedUpdateSubtitle: "可选组的选择已更改，更新前需要确认",
  groupsAdded: (names: readonly string[]) => `将添加可选组：${names.join("、")}`,
  groupsRemoved: (names: readonly string[]) => `将移除可选组：${names.join("、")}`,
  notice: {
    unreachableAsk: (serial: number | null) =>
      serial === null
        ? "无法连接整合包服务器。服主要求离线时先确认，请选择是否按上次的内容启动。"
        : `无法连接整合包服务器。已同步到本地的是第 ${serial} 版，服主要求离线时先确认，请选择是否按上次的内容启动。`,
    unreachableLaunch: (serial: number | null) =>
      serial === null
        ? "无法连接整合包服务器，将按本地已同步的版本启动。"
        : `无法连接整合包服务器，将按本地已同步的第 ${serial} 版启动。`,
    expiredWithDate: (date: string) => `此清单已于 ${date} 过期。服主很久未重新签发，未应用其中的变更，将按当前版本启动。`,
    expired: "此清单已过期。服主很久未重新签发，未应用其中的变更，将按当前版本启动。",
    retired: "此整合包已宣布停服，已停止同步更新，将按当前版本启动。",
    moved: (to: string) => `此整合包已迁至新地址：${to}。确认新主机后将改用新地址。`,
    signerRotated: (fingerprint: string) => `签名者已按背书更换密钥，新签名者指纹：${fingerprint}。`,
    newGroups: (names: readonly string[]) => `清单新增可选组：${names.join("、")}。默认已按服主配置处理，可在整合包卡中调整。`,
  },
  offlineAskTitle: "无法连接整合包服务器",
  launchPrevious: "按上次的内容启动",
  enableRestrictedAndUpdate: "开启并更新",
  unsubscribeAndDisable: "取消订阅，并停用整合包的 Mod",
  /** 服主为一版写的更新说明：整合包卡、确认卡、更新记录与首次订阅的确认页共用。 */
  notesTitle: "服主的更新说明",
  notesExpand: "展开全文",
  notesCollapse: "收起",
} as const;
