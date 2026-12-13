// 启动前门禁弹窗嵌入的自托管签名整合包提示区。
// 渲染 SignedCheckDto 的拦截（签名无效、未知签名者、密钥已吊销、需要更新应用、下载设置未开启、下载地址不加密）、
// 确认理由（新增主机含加密与局域网标记、游戏版本或加载器变化、每次先问模式、改选可选组）与通知（离线、过期、停服、迁址、换钥、新增可选组）。
// 任何卡片上都不提供「信任新的签名」或吊销后的「仍然启动」。第三方文字一律经 thirdPartyPlain 过滤。

import { Fragment, type ReactNode } from "react";
import { SIGNED_SYNC_NOTICE_COPY } from "../copy/pack-gate";
import { formatIsoDate } from "../domain/format";
import { thirdPartyPlain } from "../domain/third-party-text";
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
  /** 放在「需要确认」提示块里的按钮：整合包卡上就地确认用，启动前的确认卡不传（确认键在底栏）。 */
  confirmAction?: ReactNode;
  /** 放在拦截提示块里的按钮，用法同上。 */
  blockAction?: ReactNode;
}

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

function groupName(name: string): string {
  return thirdPartyPlain(name, "project_name");
}

function BlockCallout({ block, action }: { block: SignedBlock; action: ReactNode }) {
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
        {action !== undefined && <div className={styles.calloutAction}>{action}</div>}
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

function ConfirmCallout({ reasons, action }: { reasons: readonly SignedConfirmReason[]; action: ReactNode }) {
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
              case "groups_changed":
                return (
                  <Fragment key={`groups_changed-${index}`}>
                    {reason.added.length > 0 && <li className={styles.reason}>{SIGNED_SYNC_NOTICE_COPY.groupsAdded(reason.added.map(groupName))}</li>}
                    {reason.removed.length > 0 && <li className={styles.reason}>{SIGNED_SYNC_NOTICE_COPY.groupsRemoved(reason.removed.map(groupName))}</li>}
                  </Fragment>
                );
            }
          })}
        </ul>
        {hasUnencrypted && <p className={styles.trust}>{SIGNED_SYNC_NOTICE_COPY.unencryptedNote}</p>}
        {action !== undefined && <div className={styles.calloutAction}>{action}</div>}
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
      const when = formatIsoDate(notice.valid_until);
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
      text = SIGNED_SYNC_NOTICE_COPY.notice.newGroups(notice.groups.map((g) => groupName(g.name)));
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
export function SignedSyncNotice({ check, confirmAction, blockAction }: SignedSyncNoticeProps) {
  if (!hasSignedCheckContent(check)) return null;
  return (
    <div className={styles.content} data-signed-sync-notice="">
      {check.block !== null && <BlockCallout block={check.block} action={blockAction} />}
      {check.confirm.length > 0 && <ConfirmCallout reasons={check.confirm} action={confirmAction} />}
      {check.notices.map((notice, index) => (
        <NoticeCallout key={`${notice.kind}-${index}`} notice={notice} />
      ))}
    </div>
  );
}
