// 概览页的整合包卡。
// 平台整合包（Modrinth、CurseForge，由 ModpackCard 渲染）：来源、当前版本、跟随级别、更新备份与清除、新版本检查、
// 选版本更新、回到上一版与更新记录，以及按优先级至多两条的提示条：当前版本被撤下、检出恶意的放在卡头正下方，其余放在卡底。
// 本地文件导入的整合包（UncheckedModpackCard）只写来源与不检查更新，不调整合包更新的任何命令。
// 新版本检查与头图订阅同一个 key，打开实例页只查一次；「不跟随」时页面打开不查，点「检查更新」才订阅这一次。
// 版本表在打开下拉或点「检查更新」时才取，取到之前下拉里先放检查结果里的版本与当前版本。
// 整合包状态是本机读的：值位与操作行先用同尺寸的骨架占住，卡的外框与各行的键首帧就在。

import { useEffect, useState, type KeyboardEvent, type ReactNode } from "react";
import { modpackLabel } from "../../../copy/flows";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatBytes, formatRelative } from "../../../domain/format";
import type { Platform } from "../../../domain/types";
import { useReflow } from "../../../lib/reflow";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { describeError, networkFailureOf } from "../../../state/errors";
import { useLauncherActions, useNowSince } from "../../../state/launcher";
import {
  recheckModpack,
  useModpackSyncStatus,
  useModpackUpdate,
  useModpackVersions,
  type ModpackSyncStatusDto,
  type ModpackVersionDto,
} from "../../../state/queries/modpack";
import { checksModpackUpdate, followChecksModpackUpdate, readProjectPageUrl, useKnownModpackUpdate, type ModpackUpdateCheckDto } from "../../../state/queries/modpack-follow";
import { clearModpackVersionRequest, useModpackVersionRequest, type ModpackVersionRequest } from "../../../state/queries/pack-link";
import type { ResourceResult } from "../../../state/resource";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { KV, type KVRow } from "../../../ui/KV";
import { LabelSlot } from "../../../ui/LabelSlot";
import { Loadable } from "../../../ui/Loadable";
import { Select } from "../../../ui/Select";
import { Skeleton } from "../../../ui/Skeleton";
import { Tooltip } from "../../../ui/Tooltip";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import { HERO_COPY, SOURCE_LABEL } from "../copy";
import { CopyVersionLink } from "../follow/CopyVersionLink";
import { FollowControls } from "../follow/FollowControls";
import type { InstanceOps } from "../ops";
import { loadableView, useModuleView } from "../parts";
import {
  backupsText,
  cardNotices,
  checkLineCovered,
  checkLineOptions,
  checkLineText,
  checkLineTone,
  checkState,
  clearBlockReason,
  finishBlockReason,
  isDangerNotice,
  MSA_ACCOUNT_URL,
  otherLineText,
  pendingVersions,
  planButton,
  planLabelOptions,
  selectedChoice,
  unfinishedBody,
  updateBlockReason,
  versionChoices,
  versionName,
  versionOptions,
  type CardNotice,
  type CheckState,
  type CheckTone,
} from "./card-model";
import { MODPACK_CARD_COPY, MODPACK_CHANGES_COPY } from "./copy";
import styles from "./ModpackCard.module.css";
import type { ModpackCardProps } from "./types";

const TONE_CLASS: Readonly<Record<CheckTone, string>> = { accent: styles.accent, warn: styles.warn, danger: styles.danger };

/** 文案模板里工程名的占位：模板按它切成前后两段，中间摆经过滤的工程名。 */
const NAME_SLOT = "\u0000";

function aroundName(text: string): readonly [string, string] {
  const parts = text.split(NAME_SLOT);
  if (parts.length !== 2) throw new Error(`整合包来源里工程名应当恰好出现一次，实为 ${parts.length - 1} 次`);
  return [parts[0], parts[1]];
}

/** 打开下拉的按键，与 Select 自己认的一致：按下时先订阅版本表，选项在列表开着时到达。 */
const OPEN_KEYS: ReadonlySet<string> = new Set(["ArrowDown", "ArrowUp", "Enter", " "]);

function need<T>(value: T | null, what: string): T {
  if (value === null) throw new Error(`加载门已放行，${what}却还没读到`);
  return value;
}

export function ModpackCard({ inst, queryId, ops, onPlan, onOpenHistory, onRollback }: ModpackCardProps) {
  const pack = inst.modpack;
  if (pack === null || pack.platform === null) throw new Error(`实例 ${inst.id} 不是平台整合包，不画可更新的整合包卡`);
  const platform = pack.platform;
  const [sourceBefore, sourceAfter] = aroundName(MODPACK_CARD_COPY.source(SOURCE_LABEL[platform], NAME_SLOT));
  const status = useModpackSyncStatus(queryId);
  // 「不跟随」时玩家点了「检查更新」：只这张卡记着，头图不跟着查
  const [requested, setRequested] = useState(false);
  const update = useModpackUpdate(inst, requested);
  const known = useKnownModpackUpdate(inst.id);
  const eligible = checksModpackUpdate(inst);
  // 与 useModpackUpdate 里订阅不订阅同一个判断：状态没读到时先不查
  const on = eligible && (requested || followChecksModpackUpdate(status.data === undefined ? undefined : status.data.level));
  const [versionsWanted, setVersionsWanted] = useState(false);
  const versions = useModpackVersions(versionsWanted ? queryId : null);
  const versionRequest = useModpackVersionRequest(inst.id);
  const [requestedVersion, setRequestedVersion] = useState<ModpackVersionRequest | null>(null);
  useEffect(() => {
    if (versionRequest === null) return;
    clearModpackVersionRequest(inst.id);
    setVersionsWanted(true);
    setRequestedVersion(versionRequest);
  }, [versionRequest, inst.id]);
  const load = useModuleView(status);
  const actions = useLauncherActions();
  const run = useRunner();
  const checking = on && (update.status === "loading" || update.refreshing);
  const projectId = pack.projectId;
  // 卡此刻显示的检查结果：订阅着时取订阅的那份；此刻不该查（正在更新、损坏）时取这次会话里已知的；「不跟随」又没点过时不显示
  const shownCheck = on ? update.data : eligible ? undefined : known;

  const check = () => {
    recheckModpack(inst.id);
    setRequested(true);
    setVersionsWanted(true);
  };
  const openPage = (id: string) => void run(async () => actions.openExternal(await readProjectPageUrl(platform, id)), MODPACK_CARD_COPY.openFailed);

  const data = status.status === "ready" ? status.data : null;
  const view = loadableView(load.view);
  const notices = data === null ? [] : cardNotices(data, inst, shownCheck);
  const danger = notices.filter(isDangerNotice);
  const strip = (notice: CardNotice) => <Notice key={notice.kind} platform={platform} notice={notice} inst={inst} ops={ops} />;
  // 红色提示要等检查结果到了才出，插在最上面：下面几行滑开，不一帧跳下去
  const reflow = useReflow<HTMLDivElement>();

  return (
    <Card>
      <CardHeader
        icon="layers"
        title={MODPACK_CARD_COPY.title}
        subtitle={
          <span className={styles.source}>
            {sourceBefore}
            <ThirdPartyText text={pack.name} field="project_name" />
            {sourceAfter}
          </span>
        }
        actions={
          <>
            {projectId !== null && pack.versionId !== null && (
              <>
                <Button
                  variant="ghost"
                  size="sm"
                  icon="refresh"
                  loading={checking}
                  // 此刻不该查（正在更新、损坏）：有原因时挂原因、保持可聚焦，没有原因时原生禁用
                  disabled={!eligible && ops.modpackUpdateReason === undefined}
                  disabledReason={eligible ? undefined : ops.modpackUpdateReason}
                  onClick={check}
                >
                  {MODPACK_CARD_COPY.checkUpdates}
                </Button>
                <CopyVersionLink instanceId={inst.id} />
              </>
            )}
            {projectId !== null && (
              <Button variant="ghost" size="sm" icon="external" onClick={() => openPage(projectId)}>
                {PACK_SOURCE_COPY.viewOnPlatform(platform)}
              </Button>
            )}
          </>
        }
      />
      {load.view === "error" && status.status === "error" ? (
        // 状态读不出来：卡上的值、版本与按钮都靠它，整块换成原因与重试
        <Callout
          tone="danger"
          fullText
          action={
            <Button variant="ghost" size="sm" onClick={status.reload}>
              {MODPACK_CARD_COPY.retry}
            </Button>
          }
        >
          {describeError(status.error)}
        </Callout>
      ) : (
        <div ref={reflow} className={styles.body}>
          <Appear>{danger.map(strip)}</Appear>
          <dl className={styles.facts}>
            <Fact label={MODPACK_CARD_COPY.kvVersion}>
              <Loadable view={view} skeleton={<Skeleton shape="text" width={64} />} contentClassName={styles.text}>
                {() => <VersionValue status={need(data, "整合包状态")} />}
              </Loadable>
            </Fact>
            <Fact label={MODPACK_CARD_COPY.kvBackups} control>
              <Loadable view={view} skeleton={<Skeleton shape="text" width={120} />} contentClassName={styles.inline}>
                {() => {
                  const ready = need(data, "整合包状态");
                  return <BackupsValue instanceId={inst.id} status={ready} lock={clearBlockReason(ops, ready)} />;
                }}
              </Loadable>
            </Fact>
          </dl>
          <Loadable view={view} skeleton={<Skeleton shape="block" width="100%" height={30} radius="sm" />}>
            {() => {
              const ready = need(data, "整合包状态");
              return (
                <FollowControls
                  instanceId={inst.id}
                  platform={platform}
                  level={ready.level}
                  paused={ready.paused}
                  delistedNoted={danger.length > 0}
                  delay24h={ready.delay_24h ?? false}
                  lock={ops.settingsReason}
                />
              );
            }}
          </Loadable>
          <Loadable view={view} skeleton={<Skeleton shape="text" lines={2} width={160} />} className={styles.checkLoad}>
            {() => <CheckBlock platform={platform} state={checkState(need(data, "整合包状态"), on, eligible, update, known)} danger={danger.length > 0} onRetry={() => recheckModpack(inst.id)} />}
          </Loadable>
          <Loadable view={view} skeleton={<ActionsSkeleton />}>
            {() => (
              <VersionActions
                inst={inst}
                ops={ops}
                status={need(data, "整合包状态")}
                check={shownCheck}
                versions={versions}
                requestedVersion={requestedVersion}
                onWant={() => setVersionsWanted(true)}
                onPlan={onPlan}
                onOpenHistory={onOpenHistory}
                onRollback={onRollback}
              />
            )}
          </Loadable>
          <Appear>
            {versions.status === "error" && (
              <p key="versions-error" className={styles.inlineNote} data-versions-error="">
                <span className={styles.warn}>{networkFailureOf(versions.error) !== null ? PACK_SOURCE_COPY.checkFailed(platform) : describeError(versions.error)}</span>
                <span className={styles.lineAction}>
                  <Button variant="ghost" size="sm" icon="refresh" onClick={versions.reload}>
                    {MODPACK_CARD_COPY.retry}
                  </Button>
                </span>
              </p>
            )}
          </Appear>
          <Appear>{notices.filter((notice) => !isDangerNotice(notice)).map(strip)}</Appear>
        </div>
      )}
    </Card>
  );
}

/** 键值表的一行；control：值是 30px 高的控件，向上下吃掉行距，不把行撑高（骨架与控件一样高，数据到时行高不变）。 */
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

function VersionValue({ status }: { status: ModpackSyncStatusDto }) {
  const current = status.current;
  if (current === null || current.version_number === null) return MODPACK_CHANGES_COPY.versionUnknown;
  return <ThirdPartyText text={current.version_number} field="version" />;
}

/** 备份占用与「清除备份」：清除前经外壳的确认框说清删掉什么、能否找回。 */
function BackupsValue({ instanceId, status, lock }: { instanceId: string; status: ModpackSyncStatusDto; lock: string | undefined }) {
  const { confirm } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const total = status.backups.total_bytes;
  const clear = () => {
    void (async () => {
      const ok = await confirm({
        title: MODPACK_CARD_COPY.clearTitle,
        body: MODPACK_CARD_COPY.clearBody(formatBytes(total)),
        confirmLabel: MODPACK_CARD_COPY.clearConfirm,
        tone: "danger",
      });
      if (ok) await run(() => actions.clearModpackBackups(instanceId), MODPACK_CARD_COPY.actionError.clearBackups);
    })();
  };
  return (
    <>
      <span className={styles.text}>{backupsText(status)}</span>
      {total > 0 && (
        <Button variant="ghost" size="sm" icon="trash" disabledReason={lock} onClick={clear}>
          {MODPACK_CARD_COPY.clearBackups}
        </Button>
      )}
    </>
  );
}

/**
 * 「更新」状态行与下面的检查时刻。状态行在几句之间换字时宽度不变，离线时旁边给「重试」。
 * 检查时刻那一行总占着位置（没有可写的时刻时空着），检查结果到达时下面的内容不跳。
 * danger：卡头下有红色提示在场，与它重复的状态行不写，只留检查时刻。
 */
function CheckBlock({ platform, state, danger, onRetry }: { platform: Platform; state: CheckState | null; danger: boolean; onRetry(): void }) {
  if (state === null) return null;
  const checkedAt = <p className={styles.checkedAt}>{state.checkedAt !== null && <CheckedAt at={state.checkedAt} />}</p>;
  if (checkLineCovered(state.line, danger)) return checkedAt;
  const text = checkLineText(state.line, platform);
  const tone = checkLineTone(state.line);
  const canRetry =
    state.line.kind === "offline" ||
    (state.line.kind === "unreachable" && state.line.reason !== "key_missing" && state.line.reason !== "key_rejected");
  return (
    <div className={styles.check}>
      <p className={styles.statusLine} data-check={state.line.kind}>
        <span className={tone === null ? undefined : TONE_CLASS[tone]}>
          <LabelSlot current={text} options={checkLineOptions(state.line, platform)} align="start" />
        </span>
        {canRetry && (
          <span className={styles.lineAction}>
            <Button variant="ghost" size="sm" icon="refresh" onClick={onRetry}>
              {MODPACK_CARD_COPY.retry}
            </Button>
          </span>
        )}
      </p>
      {checkedAt}
    </div>
  );
}

/** 检查时刻多半就在刚才：写秒数的这一分钟按秒走（useNowSince），只重画这一小段。 */
function CheckedAt({ at }: { at: number }) {
  const now = useNowSince(at, 30_000);
  return MODPACK_CARD_COPY.checkedAt(formatRelative(at, now));
}

/** 操作行的骨架：目标版本下拉与更新记录按钮，与真实控件同高。主按钮要等检查结果才知道有没有，不占位。 */
function ActionsSkeleton() {
  return (
    <div className={styles.actions}>
      <Skeleton shape="block" width={112} height={30} radius="sm" />
      <span className={styles.spacer} />
      <Skeleton shape="block" width={88} height={30} radius="sm" />
    </div>
  );
}

interface VersionActionsProps {
  inst: InstanceSummary;
  ops: InstanceOps;
  status: ModpackSyncStatusDto;
  check: ModpackUpdateCheckDto | undefined;
  versions: ResourceResult<ModpackVersionDto[]>;
  /** 订阅入口版本链接交接过来的预选版本与包哈希；每次新对象都更新选中项。 */
  requestedVersion: ModpackVersionRequest | null;
  /** 打开下拉：先订阅版本表。 */
  onWant(): void;
  onPlan(target: ModpackVersionDto, expectedPackHash?: string | null): void;
  onOpenHistory(): void;
  onRollback(): void;
}

/** 目标版本下拉与「更新到…」「换到…」（选的不是当前版本时），「回到上一版」（有上一版时）与「更新记录」。 */
function VersionActions({ inst, ops, status, check, versions, requestedVersion, onWant, onPlan, onOpenHistory, onRollback }: VersionActionsProps) {
  const [picked, setPicked] = useState<string | null>(requestedVersion === null ? null : requestedVersion.versionId);
  const [prevRequested, setPrevRequested] = useState<ModpackVersionRequest | null>(requestedVersion);
  if (requestedVersion !== prevRequested) {
    setPrevRequested(requestedVersion);
    if (requestedVersion !== null) setPicked(requestedVersion.versionId);
  }
  const choices = versionChoices(status, check, versions.data === undefined ? null : versions.data);
  const choice = selectedChoice(choices, picked, check);
  const activeRequest = requestedVersion !== null && choice !== null && choice.versionId === requestedVersion.versionId ? requestedVersion : null;
  const hashMismatch = activeRequest !== null && activeRequest.packHashMatches === false;
  const blocked = updateBlockReason(ops, status, inst);
  const plan = choice === null ? null : planButton(choice, hashMismatch ? PACK_LINK_COPY.hashMismatchTitle : blocked);
  const target = status.rollback_target;
  const wantOnKey = (event: KeyboardEvent<HTMLSpanElement>) => {
    if (OPEN_KEYS.has(event.key)) onWant();
  };
  return (
    <>
      <div className={styles.actions}>
        <span className={styles.versionPick} onClickCapture={onWant} onKeyDownCapture={wantOnKey}>
          <Select
            size="sm"
            reserveWidth
            value={choice === null ? null : choice.versionId}
            onChange={setPicked}
            options={versionOptions(choices, status)}
            ariaLabel={MODPACK_CARD_COPY.versionLabel}
          />
        </span>
        <Appear itemClassName={styles.planItem}>
          {plan !== null && (
            <Button
              key="plan"
              size="sm"
              icon="download"
              disabledReason={plan.disabledReason}
              onClick={() => {
                if (hashMismatch) return;
                onPlan(plan.target, activeRequest?.packHash ?? null);
              }}
            >
              <LabelSlot current={plan.label} options={planLabelOptions(choices, plan.label)} />
            </Button>
          )}
        </Appear>
        <span className={styles.spacer} />
        {target !== null && (
          <RollbackButton label={MODPACK_CARD_COPY.rollbackTo(versionName(target.version))} disabledReason={blocked} onClick={onRollback} />
        )}
        <Button variant="ghost" size="sm" icon="history" onClick={onOpenHistory}>
          {MODPACK_CARD_COPY.history}
        </Button>
      </div>
      {hashMismatch ? (
        <Callout tone="danger" fullText announce>
          <span className={styles.noticeTitle}>{PACK_LINK_COPY.hashMismatchTitle}</span>
          <span className={styles.noticeBody}>{PACK_LINK_COPY.requestedHashMismatchBody}</span>
        </Callout>
      ) : (
        activeRequest !== null &&
        activeRequest.packHash !== null && (
          <p className={styles.inlineNote} data-pack-hash-note="">
            <span className={styles.warn}>{PACK_LINK_COPY.requestedHashPending(activeRequest.packHash)}</span>
          </p>
        )
      )}
    </>
  );
}

/** 「回到上一版」：能点时提示回到哪一版，不能点时提示原因。外层提示常驻，原因来去时按钮不重挂、不丢焦点。 */
function RollbackButton({ label, disabledReason, onClick }: { label: string; disabledReason: string | undefined; onClick(): void }) {
  return (
    <Tooltip content={label} disabled={disabledReason !== undefined}>
      <Button variant="ghost" size="sm" icon="rollback" disabledReason={disabledReason} onClick={onClick}>
        {MODPACK_CARD_COPY.rollback}
      </Button>
    </Tooltip>
  );
}

// ---------------------------------------------------------------- 提示条

function Notice({ platform, notice, inst, ops }: { platform: Platform; notice: CardNotice; inst: InstanceSummary; ops: InstanceOps }) {
  const pack = inst.modpack;
  if (pack === null) throw new Error(`实例 ${inst.id} 没有整合包记录，不画整合包提示`);
  const actions = useLauncherActions();
  const run = useRunner();
  const { replace } = useNav();
  switch (notice.kind) {
    case "unfinished": {
      const pending = notice.pending;
      const lock = finishBlockReason(ops, inst);
      const finish = (mode: "complete" | "revert") =>
        void run(() => actions.finishModpackUpdate({ instanceId: inst.id, packName: pack.name, mode, pendingKind: pending.kind, ...pendingVersions(pending) }), MODPACK_CARD_COPY.actionError.finish);
      return (
        <NoticeStrip
          tone="warn"
          kind={notice.kind}
          title={MODPACK_CARD_COPY.unfinishedTitle[pending.kind]}
          actions={
            <>
              <Button size="sm" disabledReason={lock} onClick={() => finish("complete")}>
                {MODPACK_CARD_COPY.resume}
              </Button>
              <Button variant="ghost" size="sm" disabledReason={lock} onClick={() => finish("revert")}>
                {MODPACK_CARD_COPY.revert}
              </Button>
            </>
          }
        >
          {unfinishedBody(pending)}
        </NoticeStrip>
      );
    }
    case "platform_malware":
      return (
        <NoticeStrip
          tone="danger"
          kind={notice.kind}
          title={PACK_SOURCE_COPY.platformMalwareTitle}
          actions={
            <Button variant="ghost" size="sm" icon="external" onClick={() => void run(() => actions.openExternal(MSA_ACCOUNT_URL), MODPACK_CARD_COPY.actionError.openAccountPage)}>
              {MODPACK_CARD_COPY.openAccountPage}
            </Button>
          }
        >
          {PACK_SOURCE_COPY.platformMalwareBody}
          <span className={styles.noticeLine}>{PACK_SOURCE_COPY.platformMalwareLaunched}</span>
        </NoticeStrip>
      );
    case "not_isolated":
      return (
        <NoticeStrip
          tone="warn"
          kind={notice.kind}
          actions={
            <Button variant="ghost" size="sm" icon="settings" onClick={() => replace({ page: "instance", id: inst.id, tab: "settings" })}>
              {MODPACK_CARD_COPY.openSettings}
            </Button>
          }
        >
          {MODPACK_CARD_COPY.notIsolated}
        </NoticeStrip>
      );
    case "taken_down":
      return (
        <NoticeStrip
          tone="danger"
          kind={notice.kind}
          title={PACK_SOURCE_COPY.takenDownTitle(platform)}
          actions={
            <Button variant="ghost" size="sm" icon="external" onClick={() => void run(() => actions.openExternal(MSA_ACCOUNT_URL), MODPACK_CARD_COPY.actionError.openAccountPage)}>
              {MODPACK_CARD_COPY.openAccountPage}
            </Button>
          }
        >
          {MODPACK_CARD_COPY.takenDownBody}
          {/* 不知道是否已用此版本启动过：保号的条件句常驻，另起一段 */}
          <span className={styles.noticeLine}>{MODPACK_CARD_COPY.takenDownLaunched}</span>
        </NoticeStrip>
      );
    case "content_changed":
      return (
        <NoticeStrip tone="warn" kind={notice.kind} title={MODPACK_CARD_COPY.contentChangedTitle}>
          {PACK_SOURCE_COPY.contentChangedBody(platform)}
        </NoticeStrip>
      );
    case "unlisted":
      return (
        <NoticeStrip tone="warn" kind={notice.kind}>
          {PACK_SOURCE_COPY.unlisted(platform)}
        </NoticeStrip>
      );
    case "other_line":
      return (
        <NoticeStrip tone="info" kind={notice.kind}>
          {otherLineText(notice.version)}
        </NoticeStrip>
      );
  }
}

/** 一条提示：可选的标题一行、正文、可选的一排小按钮。正文是整句说明，不截成两行。 */
function NoticeStrip({ tone, kind, title, actions, children }: { tone: "info" | "warn" | "danger"; kind: CardNotice["kind"]; title?: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <div data-notice={kind}>
      <Callout tone={tone} fullText>
        {title !== undefined && <span className={styles.noticeTitle}>{title}</span>}
        <span className={styles.noticeBody}>{children}</span>
        {actions !== undefined && <span className={styles.noticeActions}>{actions}</span>}
      </Callout>
    </div>
  );
}

// ---------------------------------------------------------------- 不检查更新的整合包

/** 本地文件导入的整合包：来源、名称与版本，以及不检查更新的说明。 */
export function UncheckedModpackCard({ inst }: { inst: InstanceSummary }) {
  const pack = inst.modpack;
  if (pack === null) throw new Error(`实例 ${inst.id} 没有整合包记录，不画整合包卡`);
  if (pack.platform !== null) throw new Error(`实例 ${inst.id} 是平台整合包，由 ModpackCard 画`);
  const rows: KVRow[] = [
    { label: MODPACK_CARD_COPY.kvSource, value: HERO_COPY.modpackLocal },
    { label: MODPACK_CARD_COPY.kvPack, value: modpackLabel(pack) },
    { label: MODPACK_CARD_COPY.kvUpdate, value: MODPACK_CARD_COPY.notCheckedLocal },
  ];
  return (
    <Card>
      <CardHeader icon="layers" title={MODPACK_CARD_COPY.title} />
      <KV rows={rows} />
    </Card>
  );
}
