// 启动前整合包门禁弹窗：外壳级浮层，挂在 AppShell 里。
// 读 state/pack-gate 的挂起请求，按 confirm、takedown、blocked 三种形态呈现：
// - confirm：需要确认的更新理由（含来源信号）与变更概要，提供「更新并启动」「按当前版本启动」「取消」；
// - takedown：当前版本已从平台撤下，按是否已用此版本启动过区分普通警告与账户安全提示（后者附微软账户安全设置入口），
//   按允许集合提供「回到上一版」「改用新版本 / 较早版本」「仍然按现有文件启动」「取消」；
// - blocked：命中安全吊销列表或平台恶意标记，绝不提供「仍然启动」；工程吊销不提供「回到上一版」，只给「停用整合包的 Mod 后转为普通实例」与「取消」。
// 整合包卡上「立即更新」挂出的同一张卡（purpose 为 update）不启动游戏：底栏去掉启动类的按钮，「更新并启动」改为「更新」。
// 签名档有新版本时，服主写的更新说明放在正文最后。
//
// 第三方文字（版本号、工程名、Mod 标题、文件名、路径）显示前一律经 thirdPartyPlain 或 ThirdPartyText 过滤。
// 关闭弹窗保留上一次提示内容、只把 open 置为 false，让 Modal 完整播完退场动画；开着时被新请求顶替则换 requestKey 重做聚焦。

import { LayoutGroup, motion, type Transition } from "framer-motion";
import { useMemo, useState, type ReactNode } from "react";
import { Icon } from "../art/Icon";
import { LOADER_NAME } from "../copy/flows";
import { MICROSOFT_ACCOUNT_SECURITY_URL, PACK_GATE_COPY } from "../copy/pack-follow";
import { PACK_GATE_DETAIL_COPY, SIGNED_SYNC_NOTICE_COPY } from "../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../copy/third-party";
import { formatBytes, formatCount, formatIsoDate } from "../domain/format";
import { filterThirdParty, thirdPartyPlain, type ThirdPartyField } from "../domain/third-party-text";
import { springs } from "../lib/motion";
import { cx } from "../lib/util";
import {
  allowedPackGateChoices,
  answerPackGate,
  signedLaunchPreviousOnly,
  usePackGatePrompt,
  type BlockCauseDto,
  type PackGateChoice,
  type PackGatePrompt,
} from "../state/pack-gate";
import { GATE_RULES, type ConfirmReasonDto, type PackLineDto, type PlanModDto } from "../state/queries/modpack";
import { requestModpackVersion } from "../state/queries/pack-link";
import { useOptionalLaunchHost } from "./host";

type GatePlanSummary = Extract<PackGatePrompt["verdict"], { kind: "confirm" }>["summary"];
import { Button } from "../ui/Button";
import { Callout } from "../ui/Callout";
import { useExternalLinkOpener } from "../ui/external-link";
import { Inset } from "../ui/Inset";
import { KV, type KVRow } from "../ui/KV";
import { AUTOFOCUS_ATTR, Modal } from "../ui/Modal";
import { Tag } from "../ui/Tag";
import { Tooltip } from "../ui/Tooltip";
import { WarnNote } from "../ui/WarnNote";
import type { SignedCheckDto } from "../state/queries/pack-signed-card";
import styles from "./PackGateDialog.module.css";
import { hasSignedCheckContent, signedBlockTone, SignedSyncNotice } from "./SignedSyncNotice";
import { UpdateNotes } from "./UpdateNotes";

// 不会出现在文案里的占位，用来切分带路径的句子，把路径交给 ThirdPartyText 渲染
const PATH_SLOT = "\u0000";

/** 每组 Mod 变更默认先显示的条数，超出后可按需展开。 */
const MOD_PREVIEW_LIMIT = 6;

/** Mod 分组展开收起时与弹窗面板共用同一条形变弹簧。 */
const MORPH: Transition = { layout: springs.morph };

const REASON_RANK: Readonly<Record<ConfirmReasonDto["kind"], number>> = {
  modified_after_publish: 0,
  content: 1,
  new_uploader: 2,
  new_dependency: 3,
  line_change: 4,
  downgrade: 5,
  mass_delete: 6,
  large_download: 7,
};

interface SplitSentence {
  lead: string;
  tail: string;
}

function splitAroundPath(template: (path: string) => string): SplitSentence {
  const parts = template(PATH_SLOT).split(PATH_SLOT);
  if (parts.length !== 2) throw new Error(`路径占位数量应为 1，实际 ${parts.length - 1}`);
  return { lead: parts[0], tail: parts[1] };
}

function formatLine(line: PackLineDto): string {
  const minecraft = thirdPartyPlain(line.minecraft, "version");
  return line.loader === null ? minecraft : `${minecraft} · ${LOADER_NAME[line.loader]}`;
}

interface GateReasonLine {
  key: string;
  lead: string;
  path: string | null;
  tail: string;
}

function compareReasons(a: ConfirmReasonDto, b: ConfirmReasonDto): number {
  const rank = REASON_RANK[a.kind] - REASON_RANK[b.kind];
  if (rank !== 0) return rank;
  if (a.kind === "content" && b.kind === "content") {
    const rule = GATE_RULES.indexOf(a.rule) - GATE_RULES.indexOf(b.rule);
    if (rule !== 0) return rule;
    return a.path < b.path ? -1 : a.path > b.path ? 1 : 0;
  }
  if (a.kind === "new_dependency" && b.kind === "new_dependency") {
    if (a.platform !== b.platform) return a.platform < b.platform ? -1 : 1;
    if (a.project_id !== b.project_id) return a.project_id < b.project_id ? -1 : 1;
    return a.key < b.key ? -1 : a.key > b.key ? 1 : 0;
  }
  return 0;
}

function formatReason(reason: ConfirmReasonDto): GateReasonLine {
  const copy = PACK_GATE_DETAIL_COPY.reason;
  const whole = (text: string): GateReasonLine => ({ key: reason.key, lead: text, path: null, tail: "" });
  switch (reason.kind) {
    case "content":
      return { key: reason.key, path: reason.path, ...splitAroundPath(copy[reason.rule]) };
    case "modified_after_publish":
      return whole(copy.modifiedAfterPublish);
    case "new_uploader":
      return whole(PACK_GATE_COPY.confirmReason.newUploader);
    case "new_dependency":
      return whole(
        PACK_GATE_COPY.confirmReason.newDependency(
          thirdPartyPlain(reason.title, "project_name"),
          reason.created_at === null ? null : formatIsoDate(reason.created_at),
          formatCount(reason.downloads),
        ),
      );
    case "line_change":
      return whole(copy.lineChange(formatLine(reason.from), formatLine(reason.to)));
    case "downgrade":
      return whole(copy.downgrade);
    case "mass_delete":
      return whole(copy.massDelete(reason.removed, reason.tracked));
    case "large_download":
      return whole(copy.largeDownload(formatBytes(reason.bytes)));
  }
}

function sortedReasonLines(reasons: readonly ConfirmReasonDto[]): GateReasonLine[] {
  return [...reasons].sort(compareReasons).map(formatReason);
}

/** 第三方文字行内展示：与页面共享部件遵循同一过滤规则与交互，不提供复制按钮。 */
function GateThirdPartyText({ text, field, className }: { text: string; field: ThirdPartyField; className?: string }) {
  const shown = useMemo(() => filterThirdParty(text, field), [text, field]);
  if (shown.kind === "hidden") {
    return (
      <span className={cx(styles.thirdParty, className)} data-third-party="hidden">
        <Tooltip content={THIRD_PARTY_COPY.hiddenWhy} wrap>
          <span className={cx(styles.thirdPartyText, styles.thirdPartyHidden)} tabIndex={0}>
            {THIRD_PARTY_COPY.hidden}
          </span>
        </Tooltip>
      </span>
    );
  }
  return (
    <span className={cx(styles.thirdParty, className)} data-third-party="text">
      <Tooltip content={shown.text} wrap>
        <span className={styles.thirdPartyText} tabIndex={0}>
          {shown.text}
        </span>
      </Tooltip>
      {shown.authored && (
        <Tooltip content={THIRD_PARTY_COPY.authoredWhy} wrap>
          <span className={styles.thirdPartyMark} tabIndex={0}>
            <Tag size="sm" tone="warn">
              {THIRD_PARTY_COPY.authored}
            </Tag>
          </span>
        </Tooltip>
      )}
      {shown.commandHint && (
        <Tooltip content={THIRD_PARTY_COPY.commandWhy} wrap>
          <span className={cx(styles.thirdPartyMark, styles.thirdPartyCommand)} tabIndex={0} role="img" aria-label={THIRD_PARTY_COPY.commandWhy}>
            <Icon name="alert" size={14} />
          </span>
        </Tooltip>
      )}
    </span>
  );
}

export interface PackGateDialogProps {
  prompt: PackGatePrompt | null;
  onAnswer(choice: PackGateChoice): void;
}

interface ShownPrompt {
  prompt: PackGatePrompt;
  seq: number;
}

/** 启动前门禁弹窗主体：按 prompt.verdict.kind 渲染对应卡片并把选择交回调用方。 */
export function PackGateDialog({ prompt, onAnswer }: PackGateDialogProps) {
  const [shown, setShown] = useState<ShownPrompt | null>(() => (prompt === null ? null : { prompt, seq: 1 }));
  if (prompt !== null && shown?.prompt !== prompt) {
    setShown({ prompt, seq: (shown?.seq ?? 0) + 1 });
  }
  if (shown === null) return null;

  const active = prompt !== null ? prompt : shown.prompt;
  const open = prompt !== null;
  const close = () => onAnswer("cancel");

  return (
    <LayoutGroup inherit={false}>
      <PackGateModal open={open} prompt={active} requestKey={shown.seq} onAnswer={onAnswer} onClose={close} />
    </LayoutGroup>
  );
}

interface PackGateModalProps {
  open: boolean;
  prompt: PackGatePrompt;
  requestKey: number;
  onAnswer(choice: PackGateChoice): void;
  onClose(): void;
}

function PackGateModal({ open, prompt, requestKey, onAnswer, onClose }: PackGateModalProps) {
  const openExternal = useExternalLinkOpener();
  const { verdict, purpose } = prompt;
  const allowed = new Set(allowedPackGateChoices(verdict, purpose));
  // 整合包卡上「立即更新」打开的卡：只更新、不启动，底栏没有启动类的按钮
  const launching = purpose === "launch";

  let icon: ReactNode;
  let title: string;
  let subtitle: string | undefined;
  let body: ReactNode;
  let footer: ReactNode;
  let layoutKey: string;

  switch (verdict.kind) {
    case "confirm": {
      const signed = verdict.signed ?? null;
      const signedBlock = signed?.block ?? null;
      if (signedBlock?.kind === "signer_revoked" && signed !== null) {
        icon = (
          <span className={styles.dangerBase}>
            <Icon name="shield" size={20} />
          </span>
        );
        title = PACK_GATE_COPY.blocked.title;
        subtitle = undefined;
        layoutKey = `confirm-signed-revoked:${requestKey}`;
        body = (
          <BlockedBody
            cause={{ kind: "revoked_project" }}
            signed={signed}
            onOpenSecurity={() => openExternal(MICROSOFT_ACCOUNT_SECURITY_URL)}
          />
        );
        footer = (
          <div className={styles.footerGroup}>
            <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...{ [AUTOFOCUS_ATTR]: "" }}>
              {PACK_GATE_COPY.blocked.cancel}
            </Button>
            <Button variant="primary" onClick={() => onAnswer("detach")} data-gate-choice="detach">
              {SIGNED_SYNC_NOTICE_COPY.unsubscribeAndDisable}
            </Button>
          </div>
        );
        break;
      }

      if (signedLaunchPreviousOnly(verdict) && signed !== null) {
        icon = (
          <span className={signedBlock !== null && signedBlockTone(signedBlock) === "danger" ? styles.dangerBase : styles.warnBase}>
            <Icon name="alert" size={20} />
          </span>
        );
        title = signedBlock !== null ? SIGNED_SYNC_NOTICE_COPY.blockTitle[signedBlock.kind] : SIGNED_SYNC_NOTICE_COPY.offlineAskTitle;
        subtitle = undefined;
        layoutKey = `confirm-signed:${requestKey}:${signedBlock?.kind ?? "offline_ask"}`;
        body = (
          <>
            <SignedSyncNotice check={signed} />
            {signed.update_notes !== null && <UpdateNotes text={signed.update_notes} />}
          </>
        );
        footer = (
          <div className={styles.footerGroup}>
            <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...{ [AUTOFOCUS_ATTR]: "" }}>
              {PACK_GATE_COPY.confirm.cancel}
            </Button>
            {allowed.has("launch_current") && (
              <Button variant="secondary" onClick={() => onAnswer("launch_current")} data-gate-choice="launch_current">
                {SIGNED_SYNC_NOTICE_COPY.launchPrevious}
              </Button>
            )}
            {allowed.has("enable_restricted") && (
              <Button variant="primary" onClick={() => onAnswer("enable_restricted")} data-gate-choice="enable_restricted">
                {SIGNED_SYNC_NOTICE_COPY.enableRestrictedAndUpdate}
              </Button>
            )}
          </div>
        );
        break;
      }

      const version = thirdPartyPlain(verdict.version_label, "version");
      const groupsChanged = signed !== null && signed.confirm.some((reason) => reason.kind === "groups_changed");
      icon = "modpack";
      title = PACK_GATE_COPY.confirm.title;
      if (groupsChanged) subtitle = launching ? SIGNED_SYNC_NOTICE_COPY.groupsChangedSubtitle : SIGNED_SYNC_NOTICE_COPY.groupsChangedUpdateSubtitle;
      else subtitle = launching ? PACK_GATE_COPY.confirm.subtitle(version) : PACK_GATE_COPY.confirm.updateSubtitle(version);
      layoutKey = `confirm:${requestKey}:${verdict.plan_digest}`;
      body = <ConfirmBody reasons={verdict.reasons} summary={verdict.summary} signed={signed} />;
      // 初始焦点落在不改动整合包的那个键上：启动前是按当前版本启动，立即更新时是取消
      footer = (
        <div className={styles.footerGroup}>
          <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...(launching ? {} : { [AUTOFOCUS_ATTR]: "" })}>
            {PACK_GATE_COPY.confirm.cancel}
          </Button>
          {launching && (
            <Button variant="secondary" onClick={() => onAnswer("launch_current")} data-gate-choice="launch_current" {...{ [AUTOFOCUS_ATTR]: "" }}>
              {PACK_GATE_COPY.confirm.launchCurrent}
            </Button>
          )}
          <Button variant="primary" onClick={() => onAnswer("update_and_launch")} data-gate-choice="update_and_launch">
            {launching ? PACK_GATE_COPY.confirm.updateAndLaunch : PACK_GATE_COPY.confirm.update}
          </Button>
        </div>
      );
      break;
    }
    case "takedown": {
      const signed = verdict.signed ?? null;
      if (signed?.block?.kind === "signer_revoked") {
        icon = (
          <span className={styles.dangerBase}>
            <Icon name="shield" size={20} />
          </span>
        );
        title = PACK_GATE_COPY.blocked.title;
        layoutKey = `takedown-signed-revoked:${requestKey}`;
        body = (
          <BlockedBody
            cause={{ kind: "revoked_project" }}
            signed={signed}
            onOpenSecurity={() => openExternal(MICROSOFT_ACCOUNT_SECURITY_URL)}
          />
        );
        footer = (
          <div className={styles.footerGroup}>
            <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...{ [AUTOFOCUS_ATTR]: "" }}>
              {PACK_GATE_COPY.blocked.cancel}
            </Button>
            <Button variant="primary" onClick={() => onAnswer("detach")} data-gate-choice="detach">
              {SIGNED_SYNC_NOTICE_COPY.unsubscribeAndDisable}
            </Button>
          </div>
        );
        break;
      }
      const version = thirdPartyPlain(verdict.version_label, "version");
      const latestChoice = verdict.latest;
      const latestLabel = latestChoice === null ? null : thirdPartyPlain(latestChoice.version_label, "version");
      const canRollBack = allowed.has("roll_back");
      const canUseLatest = allowed.has("use_latest") && latestChoice !== null && latestLabel !== null;
      icon = (
        <span className={verdict.launched_with_it ? styles.dangerBase : styles.warnBase}>
          <Icon name="alert" size={20} />
        </span>
      );
      title = PACK_GATE_COPY.takedown.title;
      layoutKey = `takedown:${requestKey}:${verdict.launched_with_it}:${canRollBack}:${canUseLatest}`;
      body = (
        <>
          {hasSignedCheckContent(signed) && <SignedSyncNotice check={signed} />}
          <TakedownBody
            version={version}
            launchedWithIt={verdict.launched_with_it}
            launchAnywayOffered={allowed.has("launch_anyway")}
            onOpenSecurity={() => openExternal(MICROSOFT_ACCOUNT_SECURITY_URL)}
          />
        </>
      );
      footer = (
        <div className={styles.footerSplit}>
          {allowed.has("launch_anyway") && (
            <Button variant="ghost" onClick={() => onAnswer("launch_anyway")} data-gate-choice="launch_anyway">
              {PACK_GATE_COPY.takedown.launchAnyway}
            </Button>
          )}
          <div className={styles.footerGroup}>
            <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...{ [AUTOFOCUS_ATTR]: "" }}>
              {PACK_GATE_COPY.takedown.cancel}
            </Button>
            {canUseLatest && (
              <Button variant={canRollBack ? "secondary" : "primary"} onClick={() => onAnswer("use_latest")} data-gate-choice="use_latest">
                {latestChoice.older ? PACK_GATE_COPY.takedown.useOlder(latestLabel) : PACK_GATE_COPY.takedown.useLatest(latestLabel)}
              </Button>
            )}
            {canRollBack && (
              <Button variant="primary" icon="rollback" onClick={() => onAnswer("roll_back")} data-gate-choice="roll_back">
                {PACK_GATE_COPY.takedown.rollBack}
              </Button>
            )}
          </div>
        </div>
      );
      break;
    }
    case "blocked": {
      const signed = verdict.signed ?? null;
      const isSignedRevoked = signed?.block?.kind === "signer_revoked";
      const canRollBack = !isSignedRevoked && allowed.has("roll_back");
      icon = (
        <span className={styles.dangerBase}>
          <Icon name="shield" size={20} />
        </span>
      );
      title = PACK_GATE_COPY.blocked.title;
      layoutKey = `blocked:${requestKey}:${isSignedRevoked ? "signer_revoked" : verdict.cause.kind}:${canRollBack}`;
      body = (
        <BlockedBody
          cause={verdict.cause}
          signed={signed}
          onOpenSecurity={() => openExternal(MICROSOFT_ACCOUNT_SECURITY_URL)}
        />
      );
      footer = (
        <div className={styles.footerGroup}>
          <Button variant="ghost" onClick={onClose} data-gate-choice="cancel" {...{ [AUTOFOCUS_ATTR]: "" }}>
            {PACK_GATE_COPY.blocked.cancel}
          </Button>
          <Button variant={canRollBack ? "secondary" : "primary"} onClick={() => onAnswer("detach")} data-gate-choice="detach">
            {isSignedRevoked ? SIGNED_SYNC_NOTICE_COPY.unsubscribeAndDisable : PACK_GATE_COPY.blocked.detach}
          </Button>
          {canRollBack && (
            <Button variant="primary" icon="rollback" onClick={() => onAnswer("roll_back")} data-gate-choice="roll_back">
              {PACK_GATE_COPY.blocked.rollBack}
            </Button>
          )}
        </div>
      );
      break;
    }
  }

  return (
    <Modal
      open={open}
      onClose={onClose}
      size="md"
      icon={icon}
      title={title}
      subtitle={subtitle}
      footer={footer}
      layoutKey={layoutKey}
      requestKey={requestKey}
    >
      <div className={styles.content} data-pack-gate={verdict.kind}>
        {body}
      </div>
    </Modal>
  );
}

function ConfirmBody({
  reasons,
  summary,
  signed,
}: {
  reasons: readonly ConfirmReasonDto[];
  summary: GatePlanSummary;
  signed: SignedCheckDto | null;
}) {
  const copy = PACK_GATE_DETAIL_COPY;
  const lines = useMemo(() => sortedReasonLines(reasons), [reasons]);
  const rows: KVRow[] = [{ label: copy.kvMods, value: copy.modsSummary(summary.added.length, summary.updated.length, summary.removed.length) }];
  if (summary.bundled_changed.length > 0) {
    rows.push({ label: copy.kvBundled, value: copy.bundledChanged(summary.bundled_changed.length) });
  }
  if (summary.scripts_changed > 0) {
    rows.push({ label: copy.kvScripts, value: copy.scriptsChanged(summary.scripts_changed) });
  }
  if (summary.player_replaced.length > 0) {
    rows.push({ label: copy.kvReplaced, value: copy.replaced(summary.player_replaced.length) });
  }
  if (summary.soft_kept.length > 0) {
    rows.push({ label: copy.kvKept, value: copy.kept(summary.soft_kept.length) });
  }
  if (summary.not_placed.length > 0) {
    rows.push({ label: copy.kvNotPlaced, value: copy.notPlaced(summary.not_placed.length) });
  }

  const modGroups: readonly { key: string; title: string; items: readonly PlanModDto[] }[] = [
    { key: "added", title: copy.addedMods, items: summary.added },
    { key: "updated", title: copy.updatedMods, items: summary.updated },
    { key: "removed", title: copy.removedMods, items: summary.removed },
  ].filter((group) => group.items.length > 0);

  return (
    <>
      {hasSignedCheckContent(signed) && <SignedSyncNotice check={signed} />}
      {lines.length > 0 && (
        <Callout tone="warn" fullText>
          <p className={styles.reasonsTitle}>{PACK_GATE_COPY.confirm.reasonsTitle}</p>
          <ul className={styles.reasons} data-gate-reasons="">
            {lines.map((item) => (
              <li key={item.key} className={styles.reason}>
                {item.lead}
                {item.path !== null && <GateThirdPartyText text={item.path} field="path" />}
                {item.tail}
              </li>
            ))}
          </ul>
          <p className={styles.trust}>{PACK_GATE_COPY.confirm.trustNote}</p>
        </Callout>
      )}
      {summary.scripts_changed > 0 && <WarnNote>{copy.scriptsNote}</WarnNote>}
      {summary.older.length > 0 && <WarnNote>{copy.olderMods(summary.older.length)}</WarnNote>}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{PACK_GATE_COPY.confirm.summaryTitle}</h3>
        <Inset>
          <KV rows={rows} />
        </Inset>
      </section>
      {modGroups.length > 0 && (
        <div className={styles.modGroups} data-gate-summary-mods="">
          {modGroups.map((group) => (
            <ModChangeGroup key={group.key} title={group.title} items={group.items} />
          ))}
        </div>
      )}
      <p className={styles.note}>{PACK_GATE_COPY.confirm.authoredNote}</p>
      {/* 放在最后：展开时只有弹窗面板跟着长高，上面的内容都不挪 */}
      {signed !== null && signed.update_notes !== null && <UpdateNotes text={signed.update_notes} />}
    </>
  );
}

function ModChangeGroup({ title, items }: { title: string; items: readonly PlanModDto[] }) {
  const [expanded, setExpanded] = useState(false);
  const shown = expanded ? items : items.slice(0, MOD_PREVIEW_LIMIT);
  const hiddenCount = items.length - shown.length;
  return (
    <motion.section className={styles.modGroup} layout="position" layoutDependency={expanded} transition={MORPH}>
      <h4 className={styles.modGroupTitle}>{title}</h4>
      <ul className={styles.modList}>
        {shown.map((mod) => (
          <li key={mod.path} className={styles.modRow}>
            {mod.title !== null ? <GateThirdPartyText text={mod.title} field="mod_title" /> : <GateThirdPartyText text={mod.file_name} field="file_name" />}
            {mod.provenance === "bundled" && (
              <Tag size="sm" tone="neutral">
                {PACK_GATE_DETAIL_COPY.fromPack}
              </Tag>
            )}
          </li>
        ))}
      </ul>
      {items.length > MOD_PREVIEW_LIMIT && (
        <Button variant="ghost" size="sm" className={styles.modMore} onClick={() => setExpanded((prev) => !prev)}>
          {expanded ? PACK_GATE_DETAIL_COPY.showLess : PACK_GATE_DETAIL_COPY.showAll(items.length, hiddenCount)}
        </Button>
      )}
    </motion.section>
  );
}

function TakedownBody({
  version,
  launchedWithIt,
  launchAnywayOffered,
  onOpenSecurity,
}: {
  version: string;
  launchedWithIt: boolean;
  /** 底栏有「仍然按现有文件启动」时才写它的后果；「立即更新」打开的卡没有这个选择。 */
  launchAnywayOffered: boolean;
  onOpenSecurity(): void;
}) {
  return (
    <>
      <Callout tone={launchedWithIt ? "danger" : "warn"} fullText announce>
        <p className={styles.calloutBody}>
          {launchedWithIt ? PACK_GATE_COPY.takedown.bodyLaunched(version) : PACK_GATE_COPY.takedown.bodyUnused(version)}
        </p>
        {launchedWithIt && (
          <div className={styles.calloutAction}>
            <Button variant="secondary" size="sm" icon="external" onClick={onOpenSecurity} data-gate-security-link="">
              {PACK_GATE_COPY.takedown.openAccountSecurity}
            </Button>
          </div>
        )}
      </Callout>
      {launchAnywayOffered && <p className={styles.note}>{PACK_GATE_COPY.takedown.launchAnywayNote}</p>}
    </>
  );
}

function BlockedCauseText({ cause }: { cause: BlockCauseDto }) {
  switch (cause.kind) {
    case "revoked_project":
      return <>{PACK_GATE_COPY.blocked.cause.revoked_project}</>;
    case "revoked_version":
      return <>{PACK_GATE_COPY.blocked.cause.revoked_version}</>;
    case "platform_malware":
      return <>{PACK_GATE_COPY.blocked.cause.platform_malware}</>;
    case "revoked_file": {
      const { lead, tail } = splitAroundPath(PACK_GATE_COPY.blocked.cause.revoked_file);
      return (
        <>
          {lead}
          <GateThirdPartyText text={cause.path} field="path" />
          {tail}
        </>
      );
    }
  }
}

function BlockedBody({
  cause,
  signed,
  onOpenSecurity,
}: {
  cause: BlockCauseDto;
  signed: SignedCheckDto | null;
  onOpenSecurity(): void;
}) {
  const isSignedRevoked = signed?.block?.kind === "signer_revoked";
  return (
    <>
      {isSignedRevoked && signed !== null ? (
        <SignedSyncNotice check={signed} />
      ) : (
        <>
          <Callout tone="danger" fullText announce>
            <p className={styles.calloutBody}>
              <BlockedCauseText cause={cause} />
            </p>
          </Callout>
          {hasSignedCheckContent(signed) && <SignedSyncNotice check={signed} />}
        </>
      )}
      <Inset as="section" className={styles.advice}>
        <p className={styles.adviceText}>{PACK_GATE_COPY.blocked.safetyAdvice}</p>
        <Button variant="secondary" size="sm" icon="external" onClick={onOpenSecurity} data-gate-security-link="">
          {PACK_GATE_COPY.blocked.openAccountSecurity}
        </Button>
      </Inset>
    </>
  );
}

/** 外壳布局里常驻的挂载点：直接订阅门禁卡容器，把挂起的卡片画在浮层根上。 */
export function PackGateDialogMount() {
  const prompt = usePackGatePrompt();
  const host = useOptionalLaunchHost();
  const handleAnswer = (choice: PackGateChoice) => {
    const current = prompt;
    answerPackGate(choice);
    if (choice === "use_latest" && current !== null) {
      if (current.verdict.kind === "takedown" && current.verdict.latest !== null) {
        requestModpackVersion(current.instanceId, {
          versionId: current.verdict.latest.version_id,
          versionLabel: current.verdict.latest.version_label,
          packHash: null,
        });
      }
      host?.go({ page: "instance", id: current.instanceId, tab: "overview" });
    }
  };
  return <PackGateDialog prompt={prompt} onAnswer={handleAnswer} />;
}
