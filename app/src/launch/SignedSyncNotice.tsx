// 启动前门禁弹窗嵌入的自托管签名整合包提示区。
// 渲染 SignedCheckDto 的拦截（签名无效、未知签名者、密钥已吊销、需要更新应用、下载设置未开启、下载地址不加密）、
// 确认理由（新增主机含加密与局域网标记、游戏版本或加载器变化、每次先问模式）与通知（离线、过期、停服、迁址、换钥、新增可选组）。
// 任何卡片上都不提供「信任新的签名」或吊销后的「仍然启动」。第三方文字一律经 thirdPartyPlain 过滤。

import { formatDate } from "../domain/format";
import { thirdPartyPlain } from "../domain/third-party-text";
import { APP_NAME } from "../lib/app-info";
import type {
  SignedBlock,
  SignedCheckDto,
  SignedConfirmReason,
  SignedHostDto,
  SignedNotice,
} from "../state/queries/pack-signed-card";
import { Callout } from "../ui/Callout";
import { Tag } from "../ui/Tag";
import styles from "./PackGateDialog.module.css";

export interface SignedSyncNoticeProps {
  check: SignedCheckDto;
}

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
      `此整合包有 ${count} 个文件的作者不允许启动器直接下载，同步这些文件依赖「设置 → 下载」中的「自动下载受限的 CurseForge 文件」。此设置目前未开启，未应用本次更新。`,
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
} as const;

/** 拦截项的色调：只差一步本机操作（更新应用、开启设置）就能同步的是 warn，其余是 danger。 */
export function signedBlockTone(block: SignedBlock): "warn" | "danger" {
  return block.kind === "needs_newer_launcher" || block.kind === "restricted_files_disabled" ? "warn" : "danger";
}

export function hasSignedCheckContent(check: SignedCheckDto | null | undefined): check is SignedCheckDto {
  return check !== null && check !== undefined && (check.block !== null || check.confirm.length > 0 || check.notices.length > 0);
}

function formatLine(line: { minecraft: string; loader: string | null }): string {
  const mc = thirdPartyPlain(line.minecraft, "version");
  return line.loader === null ? mc : `${mc} · ${thirdPartyPlain(line.loader, "version")}`;
}

function formatValidUntil(raw: string): string | null {
  const ms = Date.parse(raw);
  return Number.isNaN(ms) ? null : formatDate(ms);
}

function BlockCallout({ block }: { block: SignedBlock }) {
  const tone = signedBlockTone(block);
  let text: string;
  switch (block.kind) {
    case "signature_invalid":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.signature_invalid;
      break;
    case "unknown_signer":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.unknown_signer(block.key_id);
      break;
    case "signer_revoked":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.signer_revoked;
      break;
    case "needs_newer_launcher":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.needs_newer_launcher(block.capabilities.map((cap) => thirdPartyPlain(cap, "version")));
      break;
    case "restricted_files_disabled":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.restricted_files_disabled(block.count);
      break;
    case "http_only_downloads":
      text = SIGNED_SYNC_NOTICE_COPY.blockBody.http_only_downloads(thirdPartyPlain(block.path, "path"));
      break;
  }
  return (
    <div data-signed-block={block.kind}>
      <Callout tone={tone} fullText announce>
        <p className={styles.calloutBody}>{text}</p>
      </Callout>
    </div>
  );
}

function HostItem({ host }: { host: SignedHostDto }) {
  return (
    <li className={styles.modRow} data-signed-host={host.host}>
      <span>{thirdPartyPlain(host.host, "path")}</span>
      <Tag size="sm" tone="neutral">
        {SIGNED_SYNC_NOTICE_COPY.hostRole[host.role]}
      </Tag>
      <Tag size="sm" tone={host.encrypted ? "ok" : "warn"}>
        {host.encrypted ? SIGNED_SYNC_NOTICE_COPY.hostEncrypted : SIGNED_SYNC_NOTICE_COPY.hostUnencrypted}
      </Tag>
      {host.lan && (
        <Tag size="sm" tone="info">
          {SIGNED_SYNC_NOTICE_COPY.hostLan}
        </Tag>
      )}
    </li>
  );
}

function ConfirmCallout({ reasons }: { reasons: readonly SignedConfirmReason[] }) {
  const hasUnencrypted = reasons.some((r) => r.kind === "new_hosts" && r.hosts.some((h) => !h.encrypted));
  return (
    <div data-signed-confirm="">
      <Callout tone="warn" fullText>
        <p className={styles.reasonsTitle}>{SIGNED_SYNC_NOTICE_COPY.confirmTitle}</p>
        <ul className={styles.reasons}>
          {reasons.map((reason, index) => {
            switch (reason.kind) {
              case "new_hosts":
                return (
                  <li key={`new_hosts-${index}`} className={styles.reason}>
                    <ul className={styles.modList}>
                      {reason.hosts.map((host) => (
                        <HostItem key={`${host.role}:${host.host}`} host={host} />
                      ))}
                    </ul>
                  </li>
                );
              case "game_changed":
                return (
                  <li key={`game_changed-${index}`} className={styles.reason}>
                    {SIGNED_SYNC_NOTICE_COPY.gameChanged(formatLine(reason.from), formatLine(reason.to))}
                  </li>
                );
              case "ask_mode":
                return (
                  <li key={`ask_mode-${index}`} className={styles.reason}>
                    {reason.version !== null
                      ? SIGNED_SYNC_NOTICE_COPY.askModeWithVersion(thirdPartyPlain(reason.version, "version"), reason.serial)
                      : SIGNED_SYNC_NOTICE_COPY.askModeSerialOnly(reason.serial)}
                  </li>
                );
            }
          })}
        </ul>
        {hasUnencrypted && <p className={styles.trust}>{SIGNED_SYNC_NOTICE_COPY.unencryptedNote}</p>}
      </Callout>
    </div>
  );
}

function NoticeCallout({ notice }: { notice: SignedNotice }) {
  let tone: "info" | "warn" = "info";
  let text: string;
  switch (notice.kind) {
    case "unreachable":
      tone = "warn";
      text = notice.ask
        ? SIGNED_SYNC_NOTICE_COPY.notice.unreachableAsk(notice.serial)
        : SIGNED_SYNC_NOTICE_COPY.notice.unreachableLaunch(notice.serial);
      break;
    case "expired": {
      tone = "warn";
      const when = formatValidUntil(notice.valid_until);
      text = when === null ? SIGNED_SYNC_NOTICE_COPY.notice.expired : SIGNED_SYNC_NOTICE_COPY.notice.expiredWithDate(when);
      break;
    }
    case "retired":
      text = SIGNED_SYNC_NOTICE_COPY.notice.retired;
      break;
    case "moved":
      text = SIGNED_SYNC_NOTICE_COPY.notice.moved(thirdPartyPlain(notice.to, "path"));
      break;
    case "signer_rotated":
      text = SIGNED_SYNC_NOTICE_COPY.notice.signerRotated(notice.signer.fingerprint);
      break;
    case "new_groups":
      text = SIGNED_SYNC_NOTICE_COPY.notice.newGroups(notice.groups.map((g) => thirdPartyPlain(g.name, "project_name")));
      break;
  }
  return (
    <div data-signed-notice={notice.kind}>
      <Callout tone={tone} fullText>
        <p className={styles.calloutBody}>{text}</p>
      </Callout>
    </div>
  );
}

/** 渲染自托管签名整合包的启动前检查区块（拦截、确认理由、通知）。三者全空时不渲染。 */
export function SignedSyncNotice({ check }: SignedSyncNoticeProps) {
  if (!hasSignedCheckContent(check)) return null;
  return (
    <div className={styles.content} data-signed-sync-notice="">
      {check.block !== null && <BlockCallout block={check.block} />}
      {check.confirm.length > 0 && <ConfirmCallout reasons={check.confirm} />}
      {check.notices.map((notice, index) => (
        <NoticeCallout key={`${notice.kind}-${index}`} notice={notice} />
      ))}
    </div>
  );
}
