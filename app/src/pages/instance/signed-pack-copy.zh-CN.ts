// 实例页整合包卡（自托管签名清单档）的文案。
// 遵循落樱文案风格：书面克制、不写「你」「我」「我们」、不暗示内容经过审核。
// 第三方文字（版本号、清单地址、可选组名称与说明）由调用方经 ThirdPartyText 或 thirdPartyPlain 过滤。

import { APP_NAME } from "../../lib/app-info";
import type { SignedMode, SignedState } from "../../state/queries/pack-signed-card";

export const SIGNED_PACK_COPY = {
  title: "整合包",
  subtitle: "自托管签名清单",
  infoLabel: "自托管签名整合包",
  checkUpdates: "检查更新",
  /** 与启动前同样检查、确认并排下更新任务，更新完不启动游戏。 */
  updateNow: "立即更新",
  /** 「检查更新」的结论要确认时，打开与启动前相同的确认卡。 */
  reviewAndUpdate: "查看并更新",
  history: "更新记录",
  retry: "重试",
  kvVersion: "当前版本",
  kvSigner: "签名者指纹",
  kvManifestUrl: "清单地址",
  kvMode: "更新模式",
  versionWithSerial: (epoch: number, serial: number) => `第 ${serial} 版（纪元 ${epoch}）`,
  notApplied: "尚未同步",
  keyIdTip: (keyId: string) => `密钥号：${keyId}`,
  modeLabel: "签名整合包更新模式",
  mode: {
    auto: "自动",
    ask: "每次先问",
  } satisfies Readonly<Record<SignedMode, string>>,
  checkedAt: (when: string) => `检查于 ${when}`,
  /** 点「检查更新」后状态行说不出结果的几种情形，各写一句。 */
  checkNote: {
    paused: "更新已暂停，本次未检查新版本。如需检查，请先恢复更新。",
    not_verified: "已取得整合包清单，但未能核对更新内容。请稍后重新检查，在此之前将按当前版本启动。",
    updates_paused: `${APP_NAME}维护者已暂停整合包更新，本次未检查新版本。`,
  },
  notFound: "未找到此实例的签名订阅记录。",
  stateLabel: {
    ok: "已是最新版本",
    update_available: "有新版本可同步",
    groups_pending: "可选组已更改，下次启动或立即更新时应用",
    paused: "更新已暂停",
    expired: "清单已过期",
    retired: "此整合包已停服",
    moved: "整合包已迁址",
    signer_revoked: "签名密钥已被吊销",
  } satisfies Readonly<Record<SignedState, string>>,
  updateAvailableVersion: (version: string) => `有新版本 ${version}`,
  updateAvailableSerial: (serial: number) => `有新版本（第 ${serial} 版）`,
  notice: {
    pausedTitle: "更新已暂停",
    pausedBody: "回到上一版后已暂停启动前更新。恢复后仍按当前的更新模式处理。",
    expiredTitle: "清单已过期",
    expiredBody: "服主很久未重新签发清单，未应用其中的变更，启动时将按本地已同步的版本运行。",
    retiredTitle: "此整合包已停服",
    retiredBody: "服主已宣布此整合包停止维护，已停止同步更新。现有文件已保留。",
    movedTitle: "整合包已迁址",
    movedBody: "服主已发布新的清单地址，更新时将确认新主机地址。",
    signerRevokedTitle: "签名密钥已被吊销",
    signerRevokedBody: "此整合包的签名密钥已被维护者吊销，已停止同步并阻止启动。只可取消订阅并停用整合包管理的 Mod。",
  },
  groupsTitle: "可选组",
  groupMeta: (files: number, size: string) => `${files} 个文件 · ${size}`,
  resume: "恢复更新",
  resubscribe: "用新链接重新订阅",
  unsubscribe: "取消订阅",
  unsubscribeRevoked: "取消订阅，并停用整合包的 Mod",
  unsubscribeTitle: "取消订阅此整合包？",
  unsubscribeBody: "将移除此实例的签名订阅记录与整合包账本。已安装的 Mod、配置与存档均保留在本地。",
  unsubscribeConfirm: "取消订阅",
  unsubscribedToast: "已取消订阅",
  unsubscribedBody: "订阅记录已移除，现有文件已保留",
  unsubscribedRevokedBody: "已停用整合包管理的 Mod，现有文件已保留",
  resumedToast: "已恢复更新",
  rollbackTitle: "回滚整合包？",
  rollbackBody: (from: string, to: string) => `整合包将从 ${from} 回到 ${to}。更新时换下的文件将从备份放回。`,
  rollbackConfirm: "回滚",
  actionError: {
    check: "无法检查签名整合包更新",
    update: "无法更新签名整合包",
    mode: "更新模式未保存",
    resume: "无法恢复更新",
    groups: "可选组设置未保存",
    unsubscribe: "无法取消订阅",
    rollback: "无法回滚整合包",
  },
} as const;
