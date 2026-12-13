// 自托管签名整合包订阅确认页与重新订阅页的文案表。
// 遵循书面克制风格，不称呼用户，不暗示整合包内容已经过审核。

import { formatBytes, formatMemory } from "../../../domain/format";
import { APP_NAME } from "../../../lib/app-info";

export const SUBSCRIBE_SIGNED_COPY = {
  title: "订阅服务器整合包",
  resubscribeTitle: "使用新链接重新订阅",
  loadingPreview: "正在获取并核对整合包清单…",
  previewFailedTitle: "无法读取整合包清单",
  retryPreview: "重新获取",
  staleHint: "整合包清单在确认期间已更新，请重新获取预览并核对后再订阅。",
  reloadPreview: "重新获取预览",
  cancel: "取消",
  /** 底栏左侧，打开官网上「订阅服务器整合包」一页。 */
  docs: "查看使用文档",
  docsFailed: "无法打开使用文档",
  backToInput: "返回修改链接",
  confirmSubscribe: "确认订阅",
  confirmResubscribe: "确认重新订阅",
  resubscribing: "正在更换订阅…",
  noGameDir: "尚未读取到当前游戏目录，请稍后重试",
  /** 固定风险声明，不可跳过，不提供不再提示选项。 */
  trustWarning: "订阅之后，这位服主今后可以在这台电脑上运行任何程序。请只订阅信任的服务器。",
  /** 第三方文字来源标注。 */
  ownerAuthoredNote: "以下名称、说明与更新日志由服主提供",
  /** HTTP 不加密提示。 */
  unencryptedWarning: "传输不加密：内容受签名保护，但网络上的其他人能看到下载了哪些文件",
  /** 未能向平台核对时的说明。 */
  platformUncheckedWarning: "未能向 Modrinth 或 CurseForge 核对部分文件的来源，未核对的文件均按服主提供列出。",
  /** 所选内容有受限的 CurseForge 文件而「自动下载受限的 CurseForge 文件」未开启时，确认订阅前的询问。 */
  restrictedConfirm: {
    title: "此整合包依赖一项下载设置",
    body: (count: number) =>
      `此整合包有 ${count} 个文件的作者不允许启动器直接下载，下载这些文件依赖「设置 → 下载」中的「自动下载受限的 CurseForge 文件」，此设置目前未开启。开启后，${APP_NAME}将按文件编号生成地址直接下载。是否开启并继续订阅？`,
    confirm: "开启并订阅",
  },
  /** 清单过期提示。 */
  expiredWarning: (validUntil: string | null) =>
    validUntil === null ? "此整合包清单已超过有效期，服主长时间未重新签发。" : `此整合包清单已于 ${validUntil} 超过有效期，服主长时间未重新签发。`,
  /** 主页只显示不访问；后面接地址。 */
  homepagePrefix: "服主提供的网页地址（只作展示，不会自动访问）：",
  releaseMeta: (epoch: number, serial: number, version: string | null) =>
    version === null ? `第 ${epoch} 纪元 · 第 ${serial} 版` : `${version} · 第 ${epoch} 纪元 · 第 ${serial} 版`,
  signerSection: "签名者指纹",
  /** 后面接地址。 */
  manifestUrlPrefix: "清单地址：",
  hostsSection: "将访问的主机",
  noExtraHosts: "只从已知平台主机下载文件",
  hostRole: {
    manifest: "清单地址",
    files: "文件下载",
  },
  hostUnencryptedTag: "不加密",
  hostLanTag: "局域网",
  environmentSection: "游戏环境与推荐配置",
  gameAndLoader: (minecraft: string, loader: string) => `游戏与加载器：${minecraft} · ${loader}`,
  recommendedMemory: (mb: number) => `推荐最大内存 ${formatMemory(mb)}`,
  recommendedJava: (major: number) => `推荐 Java ${major} 及以上`,
  filesSection: "文件来源统计",
  platformFilesLabel: "来自平台",
  ownerFilesLabel: "服主自己提供",
  fileStats: (count: number, bytes: number) => `${count} 个文件 · ${formatBytes(bytes)}`,
  ownerJarsHeading: (count: number) => `服主自己提供的 jar 文件（${count} 个）`,
  noOwnerJars: "无服主自己提供的 jar 文件",
  groupsSection: "可选功能组",
  groupMeta: (files: number, bytes: number) => `${files} 个文件 · ${formatBytes(bytes)}`,
  serversSection: "固定服务器",
  serversHint: "勾选的服务器将在首次订阅后加入主页固定列表并指向此实例",
  modeSection: "更新方式",
  modeAutoTitle: "自动更新",
  modeAutoDesc: "启动前检测到新版本时自动应用，事后通知并可回滚到上一版",
  modeAskTitle: "每次先问",
  modeAskDesc: "启动前检测到新版本时先展示变更，确认后再应用",
  instanceNameSection: "新实例名称",
  instanceNameHint: "此实例将强制开启版本隔离，与现有实例互不影响",
  startedToast: (name: string) => `已开始订阅「${name}」`,
  startedBody: "进度见下载任务",
  subscribeFailedTitle: "订阅失败",
  resubscribeFailedTitle: "重新订阅失败",
  resubscribeInputDesc: "请粘贴服主提供的新签名整合包链接（以 #petalfall-key= 结尾）。核对新旧签名者后，再确认更换。",
  resubscribeInputLabel: "新的订阅链接",
  resubscribeInputPlaceholder: "https://example.org/manifest.json#petalfall-key=…",
  resubscribeEmptyError: "请输入以 #petalfall-key= 结尾的订阅链接",
  resubscribeNotSignedError: "此链接缺少 #petalfall-key= 签名公钥，请粘贴服主提供的完整订阅链接",
  resubscribeNext: "获取新清单",
  resubscribeFetching: "正在获取…",
  resubscribeKeepNote: "实例文件夹、现有存档与归属记录均将保留，只更换订阅地址与签名者。",
  oldSignerLabel: "原签名者",
  newSignerLabel: "新签名者",
  signerChangedTag: "签名者已变更",
  signerSameTag: "同一签名者",
} as const;
