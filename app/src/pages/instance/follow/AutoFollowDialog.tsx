// 首次开启「自动」跟随级别的确认弹窗。
// 宿主绘制、不可跳过、没有「以后不再询问」；展示平台工程事实与两段风险说明，所有第三方文字先经过滤，
// 确认时把预览摘要交回后端核对，内容已变动（pack_preview_stale）时自动重取并提示重新核对。

import { AnimatePresence, LayoutGroup } from "framer-motion";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { formatCount, formatDate } from "../../../domain/format";
import { useLoadingGate } from "../../../lib/loading-gate";
import { describeError, errorRecord } from "../../../state/errors";
import { useLauncherActions } from "../../../state/launcher";
import {
  autoFollowPreview,
  enableAutoFollow,
  PACK_PREVIEW_STALE,
  PACK_UPDATES_SUSPENDED,
  type AutoFollowPreviewDto,
} from "../../../state/queries/pack-follow";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Inset } from "../../../ui/Inset";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { useOpenGeneration } from "../../../ui/Popover";
import { Skeleton } from "../../../ui/Skeleton";
import { WarnNote } from "../../../ui/WarnNote";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import { SOURCE_LABEL } from "../copy";
import { formatPackLine, reasonLines } from "../modpack/plan-model";
import { SlowHint } from "../parts";
import styles from "./follow.module.css";

export interface AutoFollowDialogProps {
  open: boolean;
  instanceId: string;
  /** 「新版本发布满 24 小时后再自动应用」复选框的初始值，默认关闭。 */
  initialDelay24h?: boolean;
  /** 实例当前不可改设置时的禁用原因。 */
  lock?: string;
  onClose(): void;
  /** 成功开启自动跟随后的回调，传入此次确认的 24 小时延迟设置。 */
  onEnabled?(delay24h: boolean): void;
}

export function AutoFollowDialog(props: AutoFollowDialogProps) {
  const generation = useOpenGeneration(props.open);
  return <AnimatePresence>{props.open && <OpenAutoFollowDialog key={generation} {...props} />}</AnimatePresence>;
}

type PreviewState =
  | { status: "loading" }
  | { status: "ready"; data: AutoFollowPreviewDto }
  | { status: "error"; error: unknown };

function formatCreatedAt(raw: string | null): string | null {
  if (raw === null) return null;
  const ms = Date.parse(raw);
  return Number.isNaN(ms) ? null : formatDate(ms);
}

function OpenAutoFollowDialog({ instanceId, initialDelay24h = false, lock, onClose, onEnabled }: Omit<AutoFollowDialogProps, "open">) {
  const actions = useLauncherActions();
  const [preview, setPreview] = useState<PreviewState>({ status: "loading" });
  const [delay24h, setDelay24h] = useState(initialDelay24h);
  const [staleNotice, setStaleNotice] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const seqRef = useRef(0);
  const mountedRef = useRef(true);

  const load = useCallback(() => {
    const seq = ++seqRef.current;
    setPreview({ status: "loading" });
    void autoFollowPreview(instanceId).then(
      (data) => {
        if (!mountedRef.current || seqRef.current !== seq) return;
        setPreview({ status: "ready", data });
      },
      (error: unknown) => {
        if (!mountedRef.current || seqRef.current !== seq) return;
        setPreview({ status: "error", error });
      },
    );
  }, [instanceId]);

  useEffect(() => {
    mountedRef.current = true;
    load();
    return () => {
      mountedRef.current = false;
      seqRef.current += 1;
    };
  }, [load]);

  const gate = useLoadingGate(preview.status === "loading");
  const shown = preview.status === "ready" ? preview.data : null;
  const failed = preview.status === "error" ? preview.error : null;

  const confirm = () => {
    if (shown === null || submitting) return;
    setSubmitting(true);
    void enableAutoFollow(instanceId, shown.digest, delay24h).then(
      () => {
        if (!mountedRef.current) return;
        setSubmitting(false);
        actions.toast("success", AUTO_FOLLOW_COPY.enabledToast);
        onEnabled?.(delay24h);
        onClose();
      },
      (error: unknown) => {
        if (!mountedRef.current) return;
        setSubmitting(false);
        const { code } = errorRecord(error);
        if (code === PACK_PREVIEW_STALE) {
          setStaleNotice(true);
          load();
          return;
        }
        console.error(AUTO_FOLLOW_COPY.enableFailed, error);
        const body = code === PACK_UPDATES_SUSPENDED ? AUTO_FOLLOW_COPY.suspendedError : describeError(error);
        actions.toast("error", AUTO_FOLLOW_COPY.enableFailed, body);
      },
    );
  };

  const confirmReason =
    lock !== undefined
      ? lock
      : shown !== null
        ? undefined
        : failed !== null
          ? AUTO_FOLLOW_COPY.loadFailed
          : AUTO_FOLLOW_COPY.loading;

  const layoutKey =
    gate.view !== "content"
      ? `loading:${gate.slow}`
      : shown !== null
        ? `ready:${shown.digest}:${staleNotice}`
        : "error";

  const footer = (
    <>
      <Button onClick={onClose}>{AUTO_FOLLOW_COPY.cancel}</Button>
      <Button variant="primary" loading={submitting} disabledReason={confirmReason} onClick={confirm}>
        {AUTO_FOLLOW_COPY.confirm}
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
        title={AUTO_FOLLOW_COPY.dialogTitle}
        closeOnScrim={false}
        footer={footer}
        layoutKey={layoutKey}
      >
        <Loadable view={gate.view} skeleton={<PreviewSkeleton />} busyLabel={AUTO_FOLLOW_COPY.loading}>
          {() => {
            if (failed !== null) {
              return (
                <Callout
                  tone="danger"
                  announce
                  fullText
                  action={
                    <Button variant="ghost" size="sm" onClick={load}>
                      {AUTO_FOLLOW_COPY.retry}
                    </Button>
                  }
                >
                  <p className={styles.failTitle}>{AUTO_FOLLOW_COPY.loadFailed}</p>
                  <p className={styles.failMessage}>{describeError(failed)}</p>
                </Callout>
              );
            }
            if (shown === null) throw new Error("自动更新预览已就绪，却没有可显示的内容");
            return (
              <PreviewContent
                preview={shown}
                staleNotice={staleNotice}
                delay24h={delay24h}
                onDelayChange={setDelay24h}
              />
            );
          }}
        </Loadable>
        <SlowHint slow={gate.slow} />
      </Modal>
    </LayoutGroup>
  );
}

function PreviewSkeleton() {
  return (
    <div className={styles.skeleton}>
      <Skeleton shape="block" width="100%" height={120} radius="md" />
      <Skeleton shape="text" lines={4} />
    </div>
  );
}

interface PreviewContentProps {
  preview: AutoFollowPreviewDto;
  staleNotice: boolean;
  delay24h: boolean;
  onDelayChange(next: boolean): void;
}

function PreviewContent({ preview, staleNotice, delay24h, onDelayChange }: PreviewContentProps) {
  const copy = AUTO_FOLLOW_COPY;
  const createdAt = formatCreatedAt(preview.created_at);
  const askReasons = reasonLines({ reasons: preview.ask_first });

  return (
    <div className={styles.content}>
      {staleNotice && (
        <Callout tone="warn" announce fullText>
          <span data-stale-notice="">{copy.staleNotice}</span>
        </Callout>
      )}
      <div className={styles.packHeader}>
        <p className={styles.packTitle}>
          <ThirdPartyText text={preview.title} field="project_name" />
        </p>
        <p className={styles.note}>{copy.authoredNote}</p>
      </div>
      {preview.unlisted === true && <WarnNote>{copy.unlistedNote}</WarnNote>}
      <Inset as="section">
        <dl className={styles.facts}>
          <FactRow label={copy.kvPlatform}>{SOURCE_LABEL[preview.platform]}</FactRow>
          <FactRow label={copy.kvProjectId}>
            <span className={styles.mono}>{preview.project_id}</span>
          </FactRow>
          {preview.author !== null && (
            <FactRow label={copy.kvAuthor}>
              <ThirdPartyText text={preview.author} field="member" />
            </FactRow>
          )}
          {preview.members.length > 0 && (
            <FactRow label={copy.kvMembers}>
              <span className={styles.memberList}>
                {preview.members.map((member, index) => (
                  <ThirdPartyText key={`${index}-${member}`} text={member} field="member" />
                ))}
              </span>
            </FactRow>
          )}
          {preview.organization !== null && (
            <FactRow label={copy.kvOrganization}>
              <ThirdPartyText text={preview.organization} field="member" />
            </FactRow>
          )}
          {createdAt !== null && <FactRow label={copy.kvCreatedAt}>{createdAt}</FactRow>}
          <FactRow label={copy.kvDownloads}>{formatCount(preview.downloads)}</FactRow>
          <FactRow label={copy.kvPageUrl}>
            <span className={styles.url}>{preview.page_url}</span>
          </FactRow>
          <FactRow label={copy.kvLine}>{formatPackLine(preview.line, null)}</FactRow>
          <FactRow label={copy.kvCurrentVersion}>
            <ThirdPartyText text={preview.current_version_label} field="version" />
          </FactRow>
          <FactRow label={copy.kvTargetVersion}>
            <ThirdPartyText text={preview.target_version_label} field="version" />
          </FactRow>
          <FactRow label={copy.kvFiles}>{copy.filesSummary(preview.platform_files, preview.bundled_files)}</FactRow>
        </dl>
      </Inset>
      {askReasons.length > 0 && (
        <Callout tone="info" fullText>
          <p className={styles.askTitle}>{copy.askFirstTitle}</p>
          <ul className={styles.askList} data-ask-first="">
            {askReasons.map((reason) => (
              <li key={reason.key} className={styles.askItem}>
                {reason.lead}
                {reason.path !== null && <ThirdPartyText text={reason.path} field="path" />}
                {reason.tail}
              </li>
            ))}
          </ul>
        </Callout>
      )}
      <Callout tone="warn" fullText>
        <p className={styles.riskParagraph}>{copy.riskExecution}</p>
        <p className={styles.riskParagraph}>{copy.riskServer}</p>
      </Callout>
      <div className={styles.delayOption}>
        <Checkbox checked={delay24h} onChange={onDelayChange} label={copy.delay24hLabel} />
        <p className={styles.delayHint}>{copy.delay24hHint}</p>
      </div>
    </div>
  );
}

function FactRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className={styles.fact}>
      <dt className={styles.key}>{label}</dt>
      <dd className={styles.value}>{children}</dd>
    </div>
  );
}
