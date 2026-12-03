// 整合包平台来源相关的文案：连不上各平台的原因、引用文件不可用、平台检出恶意提示、平台化卡片文案，
// 以及整合包更新因需要手动下载而中断时的操作文案。

import type { Platform } from "../domain/types";
import type { UnreachableReason } from "../ipc/modpack-sync";
import { APP_NAME } from "../lib/app-info";

const PLATFORM_NAME: Readonly<Record<Platform, string>> = {
  modrinth: "Modrinth",
  curseforge: "CurseForge",
};

/** 平台上被整合包引用的文件不可用时的状态。 */
export type PackFileUnavailableState = "malware" | "withdrawn" | "unusable" | "missing";

/** 平台连不上时的状态行与提示文案：密钥缺失或被拒时提示更新产品后可能恢复。 */
export function unreachableText(platform: Platform, reason: UnreachableReason): string {
  const name = PLATFORM_NAME[platform];
  switch (reason) {
    case "key_missing":
    case "key_rejected":
      return `无法连接 ${name}，更新${APP_NAME}后可能恢复`;
    case "rate_limited":
      return `${name} 请求过于频繁，请稍后重试`;
    case "server_error":
      return `${name} 服务暂时不可用，请稍后重试`;
    case "incomplete":
      return `无法完整读取 ${name} 的版本信息，请稍后重试`;
    case "network":
      return `无法连接 ${name}`;
  }
}

/** 目标版本引用了平台上不可用文件时的失败说明。 */
export function fileUnavailableText(state: PackFileUnavailableState | string): string {
  switch (state) {
    case "malware":
      return "此版本引用了平台上被标记为恶意代码的文件，无法更新";
    case "withdrawn":
      return "此版本引用了平台上已撤下或归档的文件，无法更新";
    case "missing":
      return "此版本引用了平台上已不存在的文件，无法更新";
    default:
      return "此版本引用了平台上已不可用的文件，无法更新";
  }
}

/** 平台把整合包当前版本标为检出恶意时的停用说明。 */
export const platformMalwareText = "平台已将当前版本标记为恶意代码。请勿继续使用此版本，尽快切换到其他版本或停用相关 Mod。";

/** 整合包卡按平台区分的文案与恶意提示。 */
export const PACK_SOURCE_COPY = {
  platformName: (platform: Platform) => PLATFORM_NAME[platform],
  viewOnPlatform: (platform: Platform) => `在 ${PLATFORM_NAME[platform]} 上查看`,
  checkFailed: (platform: Platform) => `无法连接 ${PLATFORM_NAME[platform]}`,
  currentMissing: (platform: Platform) => `在 ${PLATFORM_NAME[platform]} 上未找到当前版本`,
  takenDownTitle: (platform: Platform) => `当前版本已从 ${PLATFORM_NAME[platform]} 撤下`,
  contentChangedBody: (platform: Platform) => `${PLATFORM_NAME[platform]} 上此版本的文件与导入时不一致。以此版本为目标的操作需要再次确认。`,
  unlisted: (platform: Platform) => `当前版本已不在 ${PLATFORM_NAME[platform]} 的版本列表中`,
  pausedDelisted: (platform: Platform) => `当前版本已从 ${PLATFORM_NAME[platform]} 撤下`,
  platformMalwareTitle: "平台已将当前版本标记为恶意代码",
  platformMalwareBody: platformMalwareText,
  platformMalwareLaunched: "如已使用此版本启动过游戏，请更改微软账户的密码并退出所有设备上的登录，检查其他常用账户，并使用杀毒软件扫描此电脑。",
} as const;

/** 从失败的整合包更新任务打开手动下载清单时的专属文案。 */
export const PACK_UPDATE_BLOCKED_COPY = {
  reupdate: "重新更新",
  restrictedOn: `已开启「自动下载受限的 CurseForge 文件」。清单中只保留${APP_NAME}无法直接下载的文件。如清单在开启此项前生成，点击「重新更新」将再次尝试。`,
  restrictedOff: `在「设置 → 下载」中开启「自动下载受限的 CurseForge 文件」后，重新更新时${APP_NAME}将先尝试直接下载。`,
} as const;
