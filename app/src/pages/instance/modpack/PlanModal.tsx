// 差异摘要与确认：在整合包卡的版本下拉里选定版本后打开。读这一刻的更新计划，列出需要确认的理由、概要、变更清单、
// 保留现有内容的配置与补账时已不在实例里的文件，确认后入队更新任务。
//
// 每次打开都从头挂载（按打开的次数换 key）：计划重新读、勾选重新开始；关上后退场播完才卸载，卸载时计划还在算就取消
// （见 useModpackPlan）。退场期间这一层的属性停在关上那一刻，画的仍是关上时的内容。
//
// 计划的摘要含玩家的选择：取消勾选了缺失文件、勾选了改用整合包版本的配置时，先按新的选择重算一次计划，重算期间仍显示
// 原来那份、确认键转圈。
// 新计划没有多出理由就以它的摘要入队；多出了就换上新计划，等玩家再次确认。
//
// 会改变布局的状态（加载门、显示的是哪份计划）都在渲染 Modal 的这一层：面板只在「读取中 / 出错 / 哪份计划」变了时量布局；
// 变更清单的展开收起经布局组带着面板形变；勾选不量布局。

import { AnimatePresence, LayoutGroup } from "framer-motion";
import { useEffect, useState } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import { formatBytes } from "../../../domain/format";
import type { Platform } from "../../../domain/types";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useNav } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { describeError } from "../../../state/errors";
import { useLauncherActions } from "../../../state/launcher";
import { modpackVersionsKey, recheckModpack, useModpackPlan, type ModpackPlanDto, type ModpackVersionDto, type PlanChoicesDto } from "../../../state/queries/modpack";
import { usePeekResource } from "../../../state/resource";
import { reimportRoute } from "../../../state/route";
import type { BlockedFileDto } from "../../../state/store";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Inset } from "../../../ui/Inset";
import { KV, type KVRow } from "../../../ui/KV";
import { LabelSlot } from "../../../ui/LabelSlot";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { useOpenGeneration } from "../../../ui/Popover";
import { Skeleton } from "../../../ui/Skeleton";
import { WarnNote } from "../../../ui/WarnNote";
import { BlockedFilesModal } from "../../discover/BlockedFilesModal";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import { SlowHint } from "../parts";
import { ChangeSections } from "./ChangeSections";
import { MODPACK_ADOPT_COPY, MODPACK_CARD_COPY, MODPACK_CHANGES_COPY, MODPACK_PLAN_COPY } from "./copy";
import {
  adoptAllState,
  adoptLabel,
  checkPlanPackHash,
  choicesFor,
  hasNewReasons,
  isDowngrade,
  isLineChange,
  keptFiles,
  loaderSummary,
  missingFiles,
  NO_CHOICES,
  planDirection,
  planDownloadBytes,
  planFailure,
  planHasNoChanges,
  reasonLines,
  restoreAllState,
  restoreLabel,
  sameChoices,
  shownChanges,
  updateSpecOf,
  versionEntry,
  versionLabel,
  type PlanFailure,
  type PlanPackHashStatus,
} from "./plan-model";
import styles from "./PlanModal.module.css";
import type { PlanModalProps } from "./types";

export function PlanModal(props: PlanModalProps) {
  if (props.open && props.target === null) throw new Error("差异摘要打开时必须给出目标版本");
  const generation = useOpenGeneration(props.open);
  const { target } = props;
  return <AnimatePresence>{props.open && target !== null && <OpenPlanModal key={generation} {...props} target={target} />}</AnimatePresence>;
}

type OpenPlanModalProps = Omit<PlanModalProps, "open" | "target"> & { target: NonNullable<PlanModalProps["target"]> };

function OpenPlanModal({ inst, queryId, target, lock, onClose }: OpenPlanModalProps) {
  const pack = inst.modpack;
  if (pack === null) throw new Error(`实例「${inst.id}」没有记下整合包来源，不能打开差异摘要`);
  const platform = pack.platform;
  if (platform === null) throw new Error(`实例「${inst.id}」的整合包来自本地文件，不能打开差异摘要`);
  const actions = useLauncherActions();
  const run = useRunner();
  const { go, replace } = useNav();
  // 计划按这份选择计算；勾选变了不立即重算，确认时才按勾选重算
  const [choices, setChoices] = useState<PlanChoicesDto>(NO_CHOICES);
  // 记没勾的而不是勾了的：缺失文件默认全部补回
  const [unchecked, setUnchecked] = useState<ReadonlySet<string>>(() => new Set());
  // 保留下来的配置默认保留，记勾了改用整合包版本的
  const [adopted, setAdopted] = useState<ReadonlySet<string>>(() => new Set());
  // 按新选择重算期间仍显示的那份计划，连同算它时的选择：哪些配置列在「保留现有内容」一节要按它算
  const [held, setHeld] = useState<{ plan: ModpackPlanDto; choices: PlanChoicesDto } | null>(null);
  const [submitting, setSubmitting] = useState(false);
  // 计划阶段因整合包本体需到 CurseForge 网页手动下载而打开的清单：关上后保留文件列表供退场播完
  const [blocked, setBlocked] = useState<{ open: boolean; files: readonly BlockedFileDto[] } | null>(null);
  const plan = useModpackPlan(queryId, target.versionId, choices);
  // 只看卡片下拉已经取到的版本表，用来在计划读到之前定标题；自己不请求
  const versions = usePeekResource<ModpackVersionDto[]>(queryId === null ? null : modpackVersionsKey(queryId));
  // 重算期间不回到读取态：内容留着，只让确认键转圈
  const gate = useLoadingGate(held === null && plan.status === "loading");

  const shown = held !== null ? held.plan : plan.status === "ready" ? plan.data : null;
  const shownChoices = held !== null ? held.choices : choices;
  // 这份计划要交回的选择：按此刻的勾选
  const wantedFor = (p: ModpackPlanDto, c: PlanChoicesDto) => choicesFor(missingFiles(p), unchecked, keptFiles(p, c), adopted);
  const failed = held === null && plan.status === "error" ? plan.error : null;
  const failure = failed === null ? null : planFailure(failed, describeError(failed));
  const expectedPackHash = target.expectedPackHash ?? null;
  const hashCheck = shown === null ? null : checkPlanPackHash(shown.pack_sha512, expectedPackHash);
  const hashMismatch = hashCheck === "mismatch";
  const settled = gate.view === "content";

  const submit = async (p: ModpackPlanDto, c: PlanChoicesDto) => {
    if (checkPlanPackHash(p.pack_sha512, expectedPackHash) === "mismatch") return;
    setSubmitting(true);
    const done = await run(() => actions.updateModpack(updateSpecOf(inst.id, pack.name, p, c)), ACTION_ERROR.updateModpack);
    if (done.ok) onClose();
    else setSubmitting(false);
  };

  // 按新选择重算的计划回来了：没有多出理由、选择也没在重算期间变过、实例此刻没被锁住且包哈希未不匹配时直接入队，否则换上新计划等再次确认。
  // 重算失败时正文换成错误与出路
  useEffect(() => {
    if (held === null || plan.status === "loading") return;
    setHeld(null);
    if (plan.status === "error") return;
    const fresh = plan.data;
    if (
      hasNewReasons(held.plan, fresh) ||
      !sameChoices(choices, wantedFor(fresh, choices)) ||
      lock !== undefined ||
      checkPlanPackHash(fresh.pack_sha512, expectedPackHash) === "mismatch"
    )
      return;
    void submit(fresh, choices);
    // submit 每次渲染都是新的函数，只在重算结果到达时调用一次
  }, [held, plan.status, plan.data, choices, unchecked, adopted, lock, expectedPackHash]);

  // 目标版本已不可用或不属于这个整合包：卡上的检查与版本表随之重取
  const stale = failure !== null && failure.kind === "stale" ? failed : null;
  useEffect(() => {
    if (stale !== null && queryId !== null) recheckModpack(queryId);
  }, [stale, queryId]);

  const confirm = () => {
    if (shown === null) throw new Error("更新计划还没读到时不能确认");
    if (hashMismatch) return;
    const wanted = wantedFor(shown, choices);
    if (sameChoices(wanted, choices)) {
      void submit(shown, choices);
      return;
    }
    setHeld({ plan: shown, choices });
    setChoices(wanted);
  };

  const toggleMissing = (path: string) =>
    setUnchecked((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  const toggleAllMissing = (restore: boolean) => setUnchecked(restore || shown === null ? new Set() : new Set(missingFiles(shown)));
  const toggleAdopt = (path: string) =>
    setAdopted((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  const toggleAllAdopt = (adopt: boolean) => setAdopted(!adopt || shown === null ? new Set() : new Set(keptFiles(shown, shownChoices)));

  const direction = planDirection(shown, versionEntry(versions, target.versionId));
  const title = direction === "switch" ? MODPACK_PLAN_COPY.titleSwitch : MODPACK_PLAN_COPY.titleUpdate;
  const confirmLabel = direction === "switch" ? MODPACK_PLAN_COPY.confirmSwitch : MODPACK_PLAN_COPY.confirmUpdate;
  const confirmReason =
    lock !== undefined
      ? lock
      : hashMismatch
        ? PACK_LINK_COPY.hashMismatchTitle
        : shown !== null
          ? undefined
          : failed !== null
            ? MODPACK_PLAN_COPY.loadFailed
            : MODPACK_PLAN_COPY.loading;
  // 读取超过 10 秒时骨架下多出一行慢提示，也要形变
  const layoutKey = !settled ? `loading:${gate.slow}` : shown !== null ? `plan:${shown.digest}:${hashCheck ?? "none"}` : failed !== null ? "error" : "loading";

  const footer = (
    <>
      <Button onClick={onClose}>{MODPACK_PLAN_COPY.cancel}</Button>
      {/* 两种说法叠在同一格里：计划读到后方向变了，确认键不变宽，「取消」不被挤动 */}
      <Button variant="primary" aria-label={confirmLabel} loading={held !== null || submitting} disabledReason={confirmReason} onClick={confirm}>
        <LabelSlot current={confirmLabel} options={[MODPACK_PLAN_COPY.confirmUpdate, MODPACK_PLAN_COPY.confirmSwitch]} />
      </Button>
    </>
  );

  return (
    <LayoutGroup inherit={false}>
      <Modal
        open
        onClose={onClose}
        size="md"
        icon="modpack"
        title={title}
        subtitle={MODPACK_PLAN_COPY.subtitle(versionLabel(pack.version), versionLabel(target.versionNumber))}
        footer={footer}
        layoutKey={layoutKey}
      >
        <Loadable view={gate.view} skeleton={<PlanSkeleton />} busyLabel={MODPACK_PLAN_COPY.loading}>
          {() => {
            if (failure !== null) {
              return (
                <PlanError
                  failure={failure}
                  platform={platform}
                  onRetry={plan.reload}
                  onViewBlocked={(files) => setBlocked({ open: true, files })}
                  onReimport={() => {
                    onClose();
                    go(reimportRoute(inst));
                  }}
                  onSettings={() => {
                    onClose();
                    replace({ page: "instance", id: inst.id, tab: "settings" });
                  }}
                />
              );
            }
            if (shown === null) throw new Error("更新计划已读到，却没有可显示的计划");
            return (
              <PlanContent
                plan={shown}
                choices={shownChoices}
                platform={platform}
                unchecked={unchecked}
                adopted={adopted}
                hashCheck={hashCheck}
                expectedPackHash={expectedPackHash}
                onToggle={toggleMissing}
                onToggleAll={toggleAllMissing}
                onToggleAdopt={toggleAdopt}
                onToggleAllAdopt={toggleAllAdopt}
              />
            );
          }}
        </Loadable>
        <SlowHint slow={gate.slow} />
      </Modal>
      {blocked !== null && (
        <BlockedFilesModal
          open={blocked.open}
          files={blocked.files}
          origin="update_failed"
          onClose={() => setBlocked({ ...blocked, open: false })}
          onAllFound={() => {
            setBlocked({ ...blocked, open: false });
            plan.reload();
          }}
        />
      )}
    </LayoutGroup>
  );
}

/** 读取中的占位：概要一块与几行清单，与读到后的开头部分同高。 */
function PlanSkeleton() {
  return (
    <div className={styles.skeleton}>
      <Skeleton shape="block" width="100%" height={92} radius="md" />
      <Skeleton shape="text" lines={4} />
    </div>
  );
}

function PlanError({
  failure,
  platform,
  onRetry,
  onViewBlocked,
  onReimport,
  onSettings,
}: {
  failure: PlanFailure;
  platform: Platform;
  onRetry(): void;
  onViewBlocked(files: readonly BlockedFileDto[]): void;
  onReimport(): void;
  onSettings(): void;
}) {
  const copy = MODPACK_PLAN_COPY;
  const action = (label: string, onClick: () => void) => (
    <Button variant="ghost" size="sm" onClick={onClick}>
      {label}
    </Button>
  );
  if (failure.kind === "offline") {
    return (
      <Callout tone="danger" announce action={action(copy.retry, onRetry)}>
        {copy.offline(platform)}
      </Callout>
    );
  }
  const actionOf = (): ReturnType<typeof action> | undefined => {
    switch (failure.kind) {
      case "blocked":
        return action(copy.viewBlocked, () => onViewBlocked(failure.files));
      case "reimport":
        return action(copy.reimport, onReimport);
      case "isolation":
        return action(MODPACK_CARD_COPY.openSettings, onSettings);
      case "other":
        return action(copy.retry, onRetry);
      // 原样重试必然同样失败：版本不可用时卡上的检查已在重做，受保护的路径要等整合包作者改
      case "stale":
      case "protected":
        return undefined;
    }
  };
  return (
    <Callout tone="danger" announce fullText action={actionOf()}>
      <p className={styles.failTitle}>{copy.loadFailed}</p>
      <p className={styles.failMessage}>{failure.message}</p>
      {failure.kind === "protected" && (
        <p className={styles.failMessage}>
          <ThirdPartyText text={failure.path} field="path" />
        </p>
      )}
    </Callout>
  );
}

interface PlanContentProps {
  plan: ModpackPlanDto;
  /** 算这份计划时的选择。 */
  choices: PlanChoicesDto;
  platform: Platform;
  unchecked: ReadonlySet<string>;
  adopted: ReadonlySet<string>;
  hashCheck: PlanPackHashStatus | null;
  expectedPackHash: string | null;
  onToggle(path: string): void;
  onToggleAll(restore: boolean): void;
  onToggleAdopt(path: string): void;
  onToggleAllAdopt(adopt: boolean): void;
}

function PlanContent({
  plan,
  choices,
  platform,
  unchecked,
  adopted,
  hashCheck,
  expectedPackHash,
  onToggle,
  onToggleAll,
  onToggleAdopt,
  onToggleAllAdopt,
}: PlanContentProps) {
  const copy = MODPACK_PLAN_COPY;
  const reasons = reasonLines(plan);
  const loader = loaderSummary(plan);
  const missing = missingFiles(plan);
  const kept = keptFiles(plan, choices);
  const rows: KVRow[] = [
    { label: copy.kvDownload, value: formatBytes(planDownloadBytes(plan)) },
    { label: copy.kvMods, value: copy.modsSummary(plan.added.length, plan.updated.length, plan.removed.length) },
  ];
  if (loader !== null) rows.push({ label: copy.kvLoader, value: <span className={styles.loader}>{loader}</span> });

  return (
    <div className={styles.content}>
      {hashCheck === "mismatch" && (
        <Callout tone="danger" fullText announce>
          <p className={styles.failTitle}>{PACK_LINK_COPY.hashMismatchTitle}</p>
          <p className={styles.failMessage}>{PACK_LINK_COPY.hashMismatchBody}</p>
        </Callout>
      )}
      {hashCheck === "unverifiable" && expectedPackHash !== null && (
        <Callout tone="warn" fullText>
          <p className={styles.failTitle}>{PACK_LINK_COPY.planHashUnverifiableTitle}</p>
          <p className={styles.failMessage}>{PACK_LINK_COPY.planHashUnverifiableBody(expectedPackHash)}</p>
        </Callout>
      )}
      {reasons.length > 0 && (
        <Callout tone="warn" fullText>
          <p className={styles.reasonsTitle}>{copy.reasonsTitle}</p>
          <ul className={styles.reasons} data-plan-reasons="">
            {reasons.map((r) => (
              <li key={r.key} className={styles.reason}>
                {r.lead}
                {r.path !== null && <ThirdPartyText text={r.path} field="path" />}
                {r.tail}
              </li>
            ))}
          </ul>
          <p className={styles.trust}>{copy.trustNote}</p>
        </Callout>
      )}
      {plan.scripts_changed > 0 && <WarnNote>{copy.scriptsNote}</WarnNote>}
      <Inset as="section">
        <KV rows={rows} />
      </Inset>
      {isDowngrade(plan) && plan.older.length > 0 && <WarnNote>{copy.downgradeWarn(plan.older.length)}</WarnNote>}
      {isLineChange(plan) && <WarnNote>{copy.lineWarn}</WarnNote>}
      <p className={styles.note}>{copy.authoredNote}</p>
      {planHasNoChanges(plan) ? <p className={styles.noChanges}>{copy.noChanges}</p> : <ChangeSections changes={shownChanges(plan, choices)} tense="plan" />}
      {kept.length > 0 && (
        <section className={styles.missing} data-plan-kept="">
          <h3 className={styles.missingTitle}>{MODPACK_CHANGES_COPY.kept}</h3>
          <p className={styles.note}>{MODPACK_CHANGES_COPY.keptNote}</p>
          <p className={styles.note}>{MODPACK_ADOPT_COPY.planNote}</p>
          <Checkbox checked={adoptAllState(kept, adopted)} onChange={onToggleAllAdopt} label={MODPACK_ADOPT_COPY.all} />
          <ul className={styles.missingList}>
            {kept.map((path) => (
              <li key={path} className={styles.missingRow}>
                <Checkbox checked={adopted.has(path)} onChange={() => onToggleAdopt(path)} ariaLabel={adoptLabel(path)} />
                <ThirdPartyText text={path} field="path" />
              </li>
            ))}
          </ul>
        </section>
      )}
      {plan.backfill !== null && <p className={styles.backfill}>{copy.backfill(platform, versionLabel(plan.backfill.version.version_number))}</p>}
      {missing.length > 0 && (
        <section className={styles.missing} data-plan-missing="">
          <h3 className={styles.missingTitle}>{copy.missingTitle}</h3>
          <p className={styles.note}>{copy.missingNote}</p>
          <p className={styles.note}>{copy.stopNotDelete}</p>
          <Checkbox checked={restoreAllState(missing, unchecked)} onChange={onToggleAll} label={copy.missingRestoreAll} />
          <ul className={styles.missingList}>
            {missing.map((path) => (
              <li key={path} className={styles.missingRow}>
                <Checkbox checked={!unchecked.has(path)} onChange={() => onToggle(path)} ariaLabel={restoreLabel(path)} />
                <ThirdPartyText text={path} field="path" />
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
