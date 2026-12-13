// 实例概览页的自托管签名整合包卡片。
// 打开实例页只读取本机绑定与已知状态（get_signed_status），不发起网络请求；仅点击「检查更新」或「立即更新」时联网核对。
// 覆盖全部八种状态：ok、update_available、groups_pending、paused、expired、retired、moved、signer_revoked。
// 签名密钥被吊销（signer_revoked）时只提供「取消订阅，并停用整合包的 Mod」；任何状态下都不提供「信任新的签名」或吊销后「仍然启动」。
// 「立即更新」与启动前走同一套检查、确认卡与更新任务，只是更新完不启动游戏。「检查更新」查出要确认的，在提示块里就地打开
// 同一张确认卡；缺「自动下载受限的 CurseForge 文件」时就地开启并更新。有新版本时显示服主为这一版写的更新说明。

import { useState, type ReactNode } from "react";
import { SIGNED_SYNC_NOTICE_COPY } from "../../copy/pack-gate";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes, formatRelative } from "../../domain/format";
import { thirdPartyPlain } from "../../domain/third-party-text";
import { hasSignedCheckContent, SignedSyncNotice } from "../../launch/SignedSyncNotice";
import { UpdateNotes } from "../../launch/UpdateNotes";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions, useNowSince } from "../../state/launcher";
import { allowedPackGateChoices } from "../../state/pack-gate";
import {
  checkSignedPackUpdates,
  resumeSignedPack,
  SIGNED_STATES,
  unsubscribeSignedPack,
  updateSignedGroups,
  updateSignedMode,
  useSignedStatus,
  type PackGateVerdictDto,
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
  /** 「立即更新」此刻不能点的原因（实例的锁、上次的整合包操作未完成、关了版本隔离）；能点为 undefined。 */
  updateLock: string | undefined;
}

type StateTone = "accent" | "warn" | "danger" | null;

const STATE_TONE: Readonly<Record<SignedState, StateTone>> = {
  ok: null,
  update_available: "accent",
  groups_pending: "accent",
  paused: "warn",
  expired: "warn",
  retired: null,
  moved: "accent",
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

type CheckNote = keyof typeof SIGNED_PACK_COPY.checkNote;

/** 上一次「检查更新」里状态行说不出来的部分；改了设置、开始更新或启动之后就不再作数。 */
interface CheckResult {
  note: CheckNote | null;
  signed: SignedCheckDto | null;
  /** 那次检查的整份结论：就地确认时照它打开确认卡，不再联网检查。 */
  verdict: PackGateVerdictDto;
}

/** 卡上能看到有新的东西可以应用的几种状态：新版本、改了可选组、迁址。 */
const UPDATABLE_STATES: ReadonlySet<SignedState> = new Set(["update_available", "groups_pending", "moved"]);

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

/** 放行的结论里，没能核对出有没有新版本的是哪一种。本机暂停时后端不取清单直接放行，结论里不带通知，按卡上的状态认。 */
function checkNoteOf(verdict: PackGateVerdictDto, paused: boolean): CheckNote | null {
  if (verdict.kind !== "proceed") return null;
  if (verdict.notice?.kind === "not_verified" || verdict.notice?.kind === "updates_paused") return verdict.notice.kind;
  return paused ? "paused" : null;
}

function checkResultOf(verdict: PackGateVerdictDto, paused: boolean): CheckResult {
  return { note: checkNoteOf(verdict, paused), signed: verdict.signed ?? null, verdict };
}

/** 结论要在确认卡上点「更新」才能应用（先问模式、迁址、内容变化这一类）：提示块里给就地确认的入口。 */
function confirmableInPlace(verdict: PackGateVerdictDto): boolean {
  return verdict.kind === "confirm" && allowedPackGateChoices(verdict, "update").includes("update_and_launch");
}

export function SignedPackCard({ inst, queryId, ops, onResubscribe, onOpenHistory, updateLock }: SignedPackCardProps) {
  const statusResource = useSignedStatus(queryId);
  const load = useModuleView(statusResource);
  const { confirm } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const bodyReflow = useReflow<HTMLDivElement>();

  const [checking, setChecking] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [savingMode, setSavingMode] = useState(false);
  const [resuming, setResuming] = useState(false);
  const [savingGroups, setSavingGroups] = useState(false);
  const [unsubscribing, setUnsubscribing] = useState(false);
  const [optimisticMode, setOptimisticMode] = useState<SignedMode | null>(null);
  const [optimisticGroups, setOptimisticGroups] = useState<readonly string[] | null>(null);
  const [lastCheck, setLastCheck] = useState<CheckResult | null>(null);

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

  // 启动前检查与更新会给出新的结论，卡上还写着「将添加可选组」或「本次未检查新版本」就与状态行对不上了
  if (lastCheck !== null && checkLock !== undefined) {
    setLastCheck(null);
  }

  const handleCheck = () => {
    setChecking(true);
    void run(async () => {
      const verdict = await checkSignedPackUpdates(inst.id);
      setLastCheck(checkResultOf(verdict, data?.paused === true));
    }, SIGNED_PACK_COPY.actionError.check).finally(() => setChecking(false));
  };

  // known 是提示块里正显示着的结论，就地确认时照它打开确认卡。排上了更新任务时返回 null，
  // 卡上的结论随之作废；没能排上的（无可更新、只能取消、在确认卡上取消）把这次的结论留在卡上
  const handleUpdateNow = (known?: PackGateVerdictDto, enableRestricted = false) => {
    setUpdating(true);
    void run(async () => {
      if (enableRestricted) await actions.updateSettings({ downloadRestrictedCurseforgeFiles: true });
      const verdict = await actions.updateSignedPackNow(inst.id, known);
      setLastCheck(verdict === null ? null : checkResultOf(verdict, data?.paused === true));
    }, SIGNED_PACK_COPY.actionError.update).finally(() => setUpdating(false));
  };

  const handleModeChange = (next: SignedMode) => {
    setOptimisticMode(next);
    setSavingMode(true);
    void run(async () => {
      await updateSignedMode(inst.id, next);
      setLastCheck(null);
    }, SIGNED_PACK_COPY.actionError.mode).then((outcome) => {
      setSavingMode(false);
      if (!outcome.ok) setOptimisticMode(null);
    });
  };

  const handleResume = () => {
    setResuming(true);
    void run(async () => {
      await resumeSignedPack(inst.id);
      setLastCheck(null);
      actions.toast("success", SIGNED_PACK_COPY.resumedToast);
    }, SIGNED_PACK_COPY.actionError.resume).finally(() => setResuming(false));
  };

  const handleToggleGroup = (groupId: string, selected: readonly string[]) => {
    const next = selected.includes(groupId) ? selected.filter((id) => id !== groupId) : [...selected, groupId];
    setOptimisticGroups(next);
    setSavingGroups(true);
    void run(async () => {
      await updateSignedGroups(inst.id, next);
      setLastCheck(null);
    }, SIGNED_PACK_COPY.actionError.groups).then((outcome) => {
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
        <div ref={bodyReflow} className={styles.body} data-signed-card="">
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
                            onChange={handleModeChange}
                            options={MODE_OPTIONS}
                            ariaLabel={SIGNED_PACK_COPY.modeLabel}
                            disabled={settingsLock !== undefined || savingMode || resuming}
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

          <Appear>{data !== null && !revoked && data.update_notes !== null && <UpdateNotes key="notes" text={data.update_notes} />}</Appear>

          <Appear>
            {data !== null && (
              <StateCallout
                key={data.state}
                status={data}
                lock={settingsLock}
                resuming={resuming}
                unsubscribing={unsubscribing}
                onResume={handleResume}
                onRevokedUnsubscribe={handleRevokedUnsubscribe}
              />
            )}
          </Appear>

          <Appear>
            {data !== null && !revoked && lastCheck !== null && (lastCheck.note !== null || hasSignedCheckContent(lastCheck.signed)) && (
              <div key="last-check" className={styles.lastCheck}>
                {lastCheck.note !== null && (
                  <div data-signed-check-note={lastCheck.note}>
                    <Callout tone={lastCheck.note === "not_verified" ? "warn" : "info"} fullText announce>
                      {SIGNED_PACK_COPY.checkNote[lastCheck.note]}
                    </Callout>
                  </div>
                )}
                {hasSignedCheckContent(lastCheck.signed) && (
                  <SignedSyncNotice
                    check={lastCheck.signed}
                    confirmAction={
                      confirmableInPlace(lastCheck.verdict) ? (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={updating}
                          disabledReason={updateLock}
                          onClick={() => handleUpdateNow(lastCheck.verdict)}
                          data-signed-action="review-update"
                        >
                          {SIGNED_PACK_COPY.reviewAndUpdate}
                        </Button>
                      ) : undefined
                    }
                    blockAction={
                      lastCheck.signed.block?.kind === "restricted_files_disabled" ? (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={updating}
                          disabledReason={updateLock}
                          onClick={() => handleUpdateNow(undefined, true)}
                          data-signed-action="enable-restricted"
                        >
                          {SIGNED_SYNC_NOTICE_COPY.enableRestrictedAndUpdate}
                        </Button>
                      ) : undefined
                    }
                  />
                )}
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
                    {UPDATABLE_STATES.has(ready.state) && (
                      <Button
                        variant="primary"
                        size="sm"
                        icon="download"
                        loading={updating}
                        disabledReason={updateLock}
                        onClick={() => handleUpdateNow()}
                        data-signed-action="update-now"
                      >
                        {SIGNED_PACK_COPY.updateNow}
                      </Button>
                    )}
                    {ready.paused && ready.state !== "paused" && (
                      <Button
                        size="sm"
                        icon="refresh"
                        loading={resuming}
                        disabledReason={settingsLock}
                        onClick={handleResume}
                        data-signed-action="resume"
                      >
                        {SIGNED_PACK_COPY.resume}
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
        <span className={styles.serial}>{serialText}</span>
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
                      <ThirdPartyText text={group.summary} field="description" />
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
  resuming,
  unsubscribing,
  onResume,
  onRevokedUnsubscribe,
}: {
  status: SignedStatusDto;
  lock: string | undefined;
  resuming: boolean;
  unsubscribing: boolean;
  onResume(): void;
  onRevokedUnsubscribe(): void;
}) {
  switch (status.state) {
    case "ok":
    case "update_available":
    case "groups_pending":
      return null;
    case "paused":
      return (
        <div data-signed-callout="paused">
          <Callout tone="warn" fullText>
            <span className={styles.noticeTitle}>{SIGNED_PACK_COPY.notice.pausedTitle}</span>
            <span className={styles.noticeBody}>{SIGNED_PACK_COPY.notice.pausedBody}</span>
            <span className={styles.noticeActions}>
              <Button size="sm" icon="refresh" loading={resuming} disabledReason={lock} onClick={onResume} data-signed-action="resume">
                {SIGNED_PACK_COPY.resume}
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
