// 实例概览页的自托管签名整合包卡片。
// 打开实例页只读取本机绑定与已知状态（get_signed_status），不发起网络请求；仅点击「检查更新」时联网核对。
// 覆盖全部十种状态：ok、update_available、paused、expired、retired、moved、needs_newer_launcher、
// signature_invalid、unknown_signer、signer_revoked。
// 签名密钥被吊销（signer_revoked）时只提供「取消订阅，并停用整合包的 Mod」；任何状态下都不提供「信任新的签名」或吊销后「仍然启动」。

import { useState, type ReactNode } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes, formatRelative } from "../../domain/format";
import { thirdPartyPlain } from "../../domain/third-party-text";
import { hasSignedCheckContent, SignedSyncNotice } from "../../launch/SignedSyncNotice";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions, useNowSince } from "../../state/launcher";
import {
  checkSignedPackUpdates,
  SIGNED_STATES,
  unsubscribeSignedPack,
  updateSignedGroups,
  updateSignedMode,
  useSignedStatus,
  type SignedCheckDto,
  type SignedGroupDto,
  type SignedMode,
  type SignedState,
  type SignedStatusDto,
} from "../../state/queries/pack-signed-card";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { Checkbox } from "../../ui/Checkbox";
import { Inset } from "../../ui/Inset";
import { LabelSlot } from "../../ui/LabelSlot";
import { Loadable } from "../../ui/Loadable";
import { SegmentedControl, type SegmentOption } from "../../ui/SegmentedControl";
import { Skeleton } from "../../ui/Skeleton";
import { Tooltip } from "../../ui/Tooltip";
import { ThirdPartyText } from "../shared/ThirdPartyText";
import type { InstanceOps } from "./ops";
import { loadableView, useModuleView } from "./parts";
import { SIGNED_PACK_COPY } from "./signed-pack-copy";
import styles from "./SignedPackCard.module.css";

export interface SignedPackCardProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  /** 点击「用新链接重新订阅」时交由宿主打开重新订阅确认页。 */
  onResubscribe(): void;
  /** 点击「更新记录」时交由宿主打开更新记录弹窗（可选）。 */
  onOpenHistory?(): void;
}

type StateTone = "accent" | "warn" | "danger" | null;

const STATE_TONE: Readonly<Record<SignedState, StateTone>> = {
  ok: null,
  update_available: "accent",
  paused: "warn",
  expired: "warn",
  retired: null,
  moved: "accent",
  needs_newer_launcher: "warn",
  signature_invalid: "danger",
  unknown_signer: "danger",
  signer_revoked: "danger",
};

const TONE_CLASS: Readonly<Record<Exclude<StateTone, null>, string>> = {
  accent: styles.accent,
  warn: styles.warn,
  danger: styles.danger,
};

const MODE_OPTIONS: readonly SegmentOption<SignedMode>[] = [
  { value: "auto", label: SIGNED_PACK_COPY.mode.auto },
  { value: "ask", label: SIGNED_PACK_COPY.mode.ask },
];

const ALL_STATE_LABELS: readonly string[] = SIGNED_STATES.map((state) => SIGNED_PACK_COPY.stateLabel[state]);

function needStatus(value: SignedStatusDto | null): SignedStatusDto {
  if (value === null) throw new Error("加载门已放行，签名整合包状态却为空");
  return value;
}

function statusLineText(status: SignedStatusDto): string {
  if (status.state === "update_available") {
    if (status.seen_version !== null) {
      return SIGNED_PACK_COPY.updateAvailableVersion(thirdPartyPlain(status.seen_version, "version"));
    }
    if (status.seen_serial !== null) {
      return SIGNED_PACK_COPY.updateAvailableSerial(status.seen_serial);
    }
  }
  return SIGNED_PACK_COPY.stateLabel[status.state];
}

export function SignedPackCard({ inst, queryId, ops, onResubscribe, onOpenHistory }: SignedPackCardProps) {
  const statusResource = useSignedStatus(queryId);
  const load = useModuleView(statusResource);
  const { confirm } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();

  const [checking, setChecking] = useState(false);
  const [savingMode, setSavingMode] = useState(false);
  const [savingGroups, setSavingGroups] = useState(false);
  const [unsubscribing, setUnsubscribing] = useState(false);
  const [optimisticMode, setOptimisticMode] = useState<SignedMode | null>(null);
  const [optimisticGroups, setOptimisticGroups] = useState<readonly string[] | null>(null);
  const [lastCheck, setLastCheck] = useState<SignedCheckDto | null>(null);

  const data = statusResource.status === "ready" ? statusResource.data : null;
  const revoked = data?.state === "signer_revoked";
  const view = loadableView(load.view);

  if (optimisticMode !== null && data !== null && data.mode === optimisticMode) {
    setOptimisticMode(null);
  }
  if (
    optimisticGroups !== null &&
    data !== null &&
    optimisticGroups.length === data.selected_groups.length &&
    optimisticGroups.every((id) => data.selected_groups.includes(id))
  ) {
    setOptimisticGroups(null);
  }

  const settingsLock = ops.settingsReason;
  const checkLock = ops.modpackUpdateReason;

  const handleCheck = () => {
    setChecking(true);
    void run(async () => {
      const verdict = await checkSignedPackUpdates(inst.id);
      setLastCheck(verdict.signed ?? null);
    }, SIGNED_PACK_COPY.actionError.check).finally(() => setChecking(false));
  };

  const handleModeChange = (next: SignedMode, resuming = false) => {
    setOptimisticMode(next);
    setSavingMode(true);
    void run(async () => {
      await updateSignedMode(inst.id, next);
      if (resuming) actions.toast("success", SIGNED_PACK_COPY.resumedToast);
    }, SIGNED_PACK_COPY.actionError.mode).then((outcome) => {
      setSavingMode(false);
      if (!outcome.ok) setOptimisticMode(null);
    });
  };

  const handleToggleGroup = (groupId: string, selected: readonly string[]) => {
    const next = selected.includes(groupId) ? selected.filter((id) => id !== groupId) : [...selected, groupId];
    setOptimisticGroups(next);
    setSavingGroups(true);
    void run(() => updateSignedGroups(inst.id, next), SIGNED_PACK_COPY.actionError.groups).then((outcome) => {
      setSavingGroups(false);
      if (!outcome.ok) setOptimisticGroups(null);
    });
  };

  const handleUnsubscribe = () => {
    void (async () => {
      const ok = await confirm({
        title: SIGNED_PACK_COPY.unsubscribeTitle,
        body: SIGNED_PACK_COPY.unsubscribeBody,
        confirmLabel: SIGNED_PACK_COPY.unsubscribeConfirm,
        tone: "danger",
      });
      if (!ok) return;
      setUnsubscribing(true);
      await run(async () => {
        await unsubscribeSignedPack(inst.id, false);
        await actions.refreshInstances();
        actions.toast("success", SIGNED_PACK_COPY.unsubscribedToast, SIGNED_PACK_COPY.unsubscribedBody);
      }, SIGNED_PACK_COPY.actionError.unsubscribe);
      setUnsubscribing(false);
    })();
  };

  const handleRevokedUnsubscribe = () => {
    setUnsubscribing(true);
    void run(async () => {
      await unsubscribeSignedPack(inst.id, true);
      await actions.refreshInstances();
      actions.toast("success", SIGNED_PACK_COPY.unsubscribedToast, SIGNED_PACK_COPY.unsubscribedRevokedBody);
    }, SIGNED_PACK_COPY.actionError.unsubscribe).finally(() => setUnsubscribing(false));
  };

  return (
    <Card>
      <CardHeader
        icon="layers"
        title={SIGNED_PACK_COPY.title}
        subtitle={SIGNED_PACK_COPY.subtitle}
        actions={
          !revoked && data !== null ? (
            <>
              <Button
                variant="ghost"
                size="sm"
                icon="refresh"
                loading={checking}
                disabledReason={checkLock}
                onClick={handleCheck}
                data-signed-action="check"
              >
                {SIGNED_PACK_COPY.checkUpdates}
              </Button>
              {onOpenHistory !== undefined && (
                <Button variant="ghost" size="sm" icon="history" onClick={onOpenHistory} data-signed-action="history">
                  {SIGNED_PACK_COPY.history}
                </Button>
              )}
            </>
          ) : undefined
        }
      />
      {load.view === "error" && statusResource.status === "error" ? (
        <Callout
          tone="danger"
          fullText
          action={
            <Button variant="ghost" size="sm" onClick={statusResource.reload}>
              {SIGNED_PACK_COPY.retry}
            </Button>
          }
        >
          {describeError(statusResource.error)}
        </Callout>
      ) : statusResource.status === "ready" && data === null ? (
        <Callout tone="warn" fullText>
          {SIGNED_PACK_COPY.notFound}
        </Callout>
      ) : (
        <div className={styles.body} data-signed-card="">
          <dl className={styles.facts}>
            <Fact label={SIGNED_PACK_COPY.kvVersion}>
              <Loadable view={view} skeleton={<Skeleton shape="text" width={96} />} contentClassName={styles.text}>
                {() => <VersionFact status={needStatus(data)} />}
              </Loadable>
            </Fact>
            <Fact label={SIGNED_PACK_COPY.kvSigner}>
              <Loadable view={view} skeleton={<Skeleton shape="text" width={140} />} contentClassName={styles.mono}>
                {() => {
                  const ready = needStatus(data);
                  return (
                    <Tooltip content={SIGNED_PACK_COPY.keyIdTip(ready.signer.key_id)}>
                      <span className={styles.mono} data-signed-fingerprint="">
                        {ready.signer.fingerprint}
                      </span>
                    </Tooltip>
                  );
                }}
              </Loadable>
            </Fact>
            <Fact label={SIGNED_PACK_COPY.kvManifestUrl}>
              <Loadable view={view} skeleton={<Skeleton shape="text" width={180} />} contentClassName={styles.text}>
                {() => <ThirdPartyText text={needStatus(data).manifest_url} field="path" />}
              </Loadable>
            </Fact>
            {!revoked && (
              <Fact label={SIGNED_PACK_COPY.kvMode} control>
                <Loadable view={view} skeleton={<Skeleton shape="block" width={132} height={30} radius="sm" />}>
                  {() => {
                    const ready = needStatus(data);
                    const mode = optimisticMode ?? ready.mode;
                    return (
                      <Tooltip content={settingsLock} wrap disabled={settingsLock === undefined}>
                        <span className={styles.locked} tabIndex={settingsLock === undefined ? undefined : 0}>
                          <SegmentedControl
                            size="sm"
                            value={mode}
                            onChange={(next) => handleModeChange(next)}
                            options={MODE_OPTIONS}
                            ariaLabel={SIGNED_PACK_COPY.modeLabel}
                            disabled={settingsLock !== undefined || savingMode}
                          />
                        </span>
                      </Tooltip>
                    );
                  }}
                </Loadable>
              </Fact>
            )}
          </dl>

          <Loadable view={view} skeleton={<Skeleton shape="text" lines={2} width={160} />} className={styles.checkLoad}>
            {() => <StatusBlock status={needStatus(data)} />}
          </Loadable>

          <Appear>
            {data !== null && (
              <StateCallout
                key={data.state}
                status={data}
                lock={settingsLock}
                savingMode={savingMode}
                unsubscribing={unsubscribing}
                onResume={() => handleModeChange("auto", true)}
                onResubscribe={onResubscribe}
                onRevokedUnsubscribe={handleRevokedUnsubscribe}
              />
            )}
          </Appear>

          <Appear>
            {data !== null && !revoked && hasSignedCheckContent(lastCheck) && (
              <div key="last-check">
                <SignedSyncNotice check={lastCheck} />
              </div>
            )}
          </Appear>

          {data !== null && !revoked && data.groups.length > 0 && (
            <GroupsSection
              groups={data.groups}
              selected={optimisticGroups ?? data.selected_groups}
              disabledReason={settingsLock}
              busy={savingGroups}
              onToggle={(groupId) => handleToggleGroup(groupId, optimisticGroups ?? data.selected_groups)}
            />
          )}

          {!revoked && (
            <Loadable view={view} skeleton={<ActionsSkeleton />}>
              {() => {
                const ready = needStatus(data);
                return (
                  <div className={styles.actions}>
                    {ready.paused && ready.state !== "paused" && (
                      <Button
                        size="sm"
                        icon="refresh"
                        loading={savingMode}
                        disabledReason={settingsLock}
                        onClick={() => handleModeChange("auto", true)}
                        data-signed-action="resume"
                      >
                        {SIGNED_PACK_COPY.resumeAuto}
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="sm"
                      icon="link"
                      disabledReason={settingsLock}
                      onClick={onResubscribe}
                      data-signed-action="resubscribe"
                    >
                      {SIGNED_PACK_COPY.resubscribe}
                    </Button>
                    <span className={styles.spacer} />
                    <Button
                      variant="ghost"
                      size="sm"
                      icon="trash"
                      loading={unsubscribing}
                      disabledReason={settingsLock}
                      onClick={handleUnsubscribe}
                      data-signed-action="unsubscribe"
                    >
                      {SIGNED_PACK_COPY.unsubscribe}
                    </Button>
                  </div>
                );
              }}
            </Loadable>
          )}
        </div>
      )}
    </Card>
  );
}

function Fact({ label, control = false, children }: { label: string; control?: boolean; children: ReactNode }) {
  return (
    <div className={styles.fact}>
      <dt className={styles.key}>{label}</dt>
      <dd className={styles.value} data-control={control || undefined}>
        {children}
      </dd>
    </div>
  );
}

function VersionFact({ status }: { status: SignedStatusDto }) {
  if (status.applied_serial === null) {
    return <span className={styles.text}>{SIGNED_PACK_COPY.notApplied}</span>;
  }
  const serialText = SIGNED_PACK_COPY.versionWithSerial(status.epoch, status.applied_serial);
  if (status.seen_version !== null && status.seen_serial === status.applied_serial) {
    return (
      <>
        <ThirdPartyText text={status.seen_version} field="version" />
        <span className={styles.text}>{serialText}</span>
      </>
    );
  }
  return <span className={styles.text}>{serialText}</span>;
}

function StatusBlock({ status }: { status: SignedStatusDto }) {
  const text = statusLineText(status);
  const tone = STATE_TONE[status.state];
  const options = ALL_STATE_LABELS.includes(text) ? ALL_STATE_LABELS : [...ALL_STATE_LABELS, text];
  return (
    <div className={styles.check}>
      <p className={styles.statusLine} data-signed-state={status.state}>
        <span className={tone === null ? undefined : TONE_CLASS[tone]}>
          <LabelSlot current={text} options={options} align="start" />
        </span>
      </p>
      <p className={styles.checkedAt}>{status.checked_at !== null && <CheckedAt at={status.checked_at} />}</p>
    </div>
  );
}

function CheckedAt({ at }: { at: number }) {
  const now = useNowSince(at, 30_000);
  return SIGNED_PACK_COPY.checkedAt(formatRelative(at, now));
}

function ActionsSkeleton() {
  return (
    <div className={styles.actions}>
      <Skeleton shape="block" width={128} height={30} radius="sm" />
      <span className={styles.spacer} />
      <Skeleton shape="block" width={88} height={30} radius="sm" />
    </div>
  );
}

function GroupsSection({
  groups,
  selected,
  disabledReason,
  busy,
  onToggle,
}: {
  groups: readonly SignedGroupDto[];
  selected: readonly string[];
  disabledReason: string | undefined;
  busy: boolean;
  onToggle(groupId: string): void;
}) {
  return (
    <section className={styles.groups} data-signed-groups="">
      <h4 className={styles.groupsTitle}>{SIGNED_PACK_COPY.groupsTitle}</h4>
      <Inset>
        <ul className={styles.groupList}>
          {groups.map((group) => {
            const checked = selected.includes(group.id);
            return (
              <li key={group.id} className={styles.groupRow} data-signed-group={group.id}>
                <div className={styles.groupMain}>
                  <Checkbox
                    checked={checked}
                    disabled={busy}
                    disabledReason={disabledReason}
                    onChange={() => onToggle(group.id)}
                    label={<ThirdPartyText text={group.name} field="project_name" />}
                  />
                  {group.summary !== null && (
                    <p className={styles.groupSummary}>
                      <ThirdPartyText text={group.summary} field="version_name" />
                    </p>
                  )}
                </div>
                <span className={styles.groupMeta}>{SIGNED_PACK_COPY.groupMeta(group.files, formatBytes(group.bytes))}</span>
              </li>
            );
          })}
        </ul>
      </Inset>
    </section>
  );
}

function StateCallout({
  status,
  lock,
  savingMode,
  unsubscribing,
  onResume,
  onResubscribe,
  onRevokedUnsubscribe,
}: {
  status: SignedStatusDto;
  lock: string | undefined;
  savingMode: boolean;
  unsubscribing: boolean;
  onResume(): void;
  onResubscribe(): void;
  onRevokedUnsubscribe(): void;
}) {
  switch (status.state) {
    case "ok":
    case "update_available":
      return null;
    case "paused":
      return (
        <div data-signed-callout="paused">
          <Callout tone="warn" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.pausedTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.pausedBody}</span>
            <span className={styles.noticeActions}>
              <Button size="sm" icon="refresh" loading={savingMode} disabledReason={lock} onClick={onResume} data-signed-action="resume">
                {SIGNED_PACK_COPY.resumeAuto}
              </Button>
            </span>
          </Callout>
        </div>
      );
    case "expired":
      return (
        <div data-signed-callout="expired">
          <Callout tone="warn" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.expiredTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.expiredBody}</span>
          </Callout>
        </div>
      );
    case "retired":
      return (
        <div data-signed-callout="retired">
          <Callout tone="info" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.retiredTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.retiredBody}</span>
          </Callout>
        </div>
      );
    case "moved":
      return (
        <div data-signed-callout="moved">
          <Callout tone="info" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.movedTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.movedBody}</span>
          </Callout>
        </div>
      );
    case "needs_newer_launcher":
      return (
        <div data-signed-callout="needs_newer_launcher">
          <Callout tone="warn" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.needsNewerTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.needsNewerBody}</span>
          </Callout>
        </div>
      );
    case "signature_invalid":
      return (
        <div data-signed-callout="signature_invalid">
          <Callout tone="danger" fullText announce>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.signatureInvalidTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.signatureInvalidBody}</span>
          </Callout>
        </div>
      );
    case "unknown_signer":
      return (
        <div data-signed-callout="unknown_signer">
          <Callout tone="danger" fullText announce>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.unknownSignerTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.unknownSignerBody}</span>
            <span className={styles.noticeActions}>
              <Button variant="secondary" size="sm" icon="link" disabledReason={lock} onClick={onResubscribe} data-signed-action="resubscribe-callout">
                {SIGNED_PACK_COPY.resubscribe}
              </Button>
            </span>
          </Callout>
        </div>
      );
    case "signer_revoked":
      return (
        <div data-signed-callout="signer_revoked">
          <Callout tone="danger" fullText announce>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.signerRevokedTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.signerRevokedBody}</span>
            <span className={styles.noticeActions}>
              <Button
                variant="danger"
                size="sm"
                icon="trash"
                loading={unsubscribing}
                disabledReason={lock}
                onClick={onRevokedUnsubscribe}
                data-signed-action="unsubscribe-revoked"
              >
                {SIGNED_PACK_COPY.unsubscribeRevoked}
              </Button>
            </span>
          </Callout>
        </div>
      );
  }
}
