// 发布为服务器整合包弹窗：
// 第一步配置纳入目录与顶层文件、逐项同步策略、文件清单与可选组分组、固定服务器、清单地址与发布选项；
// 第二步管理发布密钥（首次生成并强制导出 .petalfall-keys 备份、换机导入备份、使用备用密钥换钥），输入签名口令与输出文件夹；
// 发布期间展示分步进度并支持取消；完成后展示结果统计、订阅链接复制、打开输出文件夹与上传顺序说明。

import { useReducedMotionConfig } from "framer-motion";
import { useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Icon } from "../../art/Icon";
import { Spinner } from "../../art/Spinner";
import { LOADER_NAME } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { DOCS_PUBLISH_PACK_URL } from "../../lib/app-info";
import { useLoadingGate } from "../../lib/loading-gate";
import { useRunner } from "../../shell/useRunner";
import { useShell } from "../../shell/shell";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { usePackPublishPreview } from "../../state/queries/pack-publish";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Tag } from "../../ui/Tag";
import { PUBLISH_COPY } from "./publish-copy";
import styles from "./PublishPackModal.module.css";
import { ConfigureStep, type ConfigTab } from "./publish-pack/ConfigureStep";
import {
  CONFIGURE_FIELD_TAB,
  CONFIGURE_FIELDS,
  configureIssues,
  flaggedIssues,
  initialPublishDraft,
  restrictedFileCount,
  type ConfigureField,
  type ConfigureIssue,
  type PublishDraft,
} from "./publish-pack/draft";
import { useGroupForms } from "./publish-pack/GroupsPanel";
import { PublishKeyAndOutputStep } from "./publish-pack/PublishKeyAndOutputStep";
import { PublishProgress, PublishResult, usePublishTask } from "./publish-pack/PublishTask";
import { usePublisherKeys } from "./publish-pack/usePublisherKeys";

export {
  buildPublishOptions,
  configureValidationError,
  effectiveSource,
  includedFilesOf,
  initialPublishDraft,
  publishSubmitReason,
  restrictedFileCount,
  suggestPackId,
  validateFilesBaseUrl,
  validateManifestUrl,
  validateOptionalUrl,
  validatePackId,
  type PublishDraft,
} from "./publish-pack/draft";

export interface PublishPackModalProps {
  inst: InstanceSummary;
  /** 实例此刻无法发布的原因（与头图菜单项同一条）；能发布为 undefined。 */
  lockReason: string | undefined;
  onClose(): void;
}

/** 底栏按钮左边的一行：主按钮为什么还不能点。 */
function FootReason({ children, flagged = false, onJump }: { children: string; flagged?: boolean; onJump?: () => void }) {
  const text = <span className={styles.footReasonText}>{children}</span>;
  return (
    <div className={styles.footReason} data-flagged={flagged || undefined}>
      {flagged && <Icon name="alert" size={14} />}
      {onJump === undefined ? (
        text
      ) : (
        <button type="button" className={styles.footJump} onClick={onJump}>
          {text}
        </button>
      )}
    </div>
  );
}

export function PublishPackModal({ inst, lockReason, onClose }: PublishPackModalProps) {
  const { tier } = useShell();
  const run = useRunner();
  const actions = useLauncherActions();
  const gameDir = useLauncherSelector((s) => s.settings?.gameDir ?? null);
  const compact = tier === "compact";

  const preview = usePackPublishPreview(inst.id);
  const gate = useLoadingGate(preview.status === "loading");
  const configTabsId = useId();

  const [configTab, setConfigTab] = useState<ConfigTab>("basics");
  const [filesOpen, setFilesOpen] = useState(false);
  const [draft, setDraft] = useState<PublishDraft | null>(null);
  const [touched, setTouched] = useState<ReadonlySet<ConfigureField>>(new Set());
  const bodyRef = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotionConfig() === true;
  const mountedRef = useRef(true);
  const groupForms = useGroupForms(draft, setDraft);

  if (draft === null && preview.status === "ready") {
    setDraft(initialPublishDraft(preview.data, inst.name));
  }

  const { keyProps, clearPassphrases, setSignPassphrase, setActionError } = usePublisherKeys({
    inst, preview, draft, setDraft, gameDir, mountedRef,
  });
  const { publisher, keyBusy, destination, signPassphrase, firstKeyMode, managePanel } = keyProps;

  const loader =
    inst.loader === "vanilla"
      ? null
      : inst.loaderVersion === null
        ? LOADER_NAME[inst.loader]
        : `${LOADER_NAME[inst.loader]} ${inst.loaderVersion}`;

  const settled = gate.view === "content";
  const ready = settled && preview.status === "ready" && draft !== null;
  const blocked = ready ? preview.data.blocked : null;

  const issues = ready ? configureIssues(draft) : [];
  const flagged = flaggedIssues(issues, touched);
  const firstIssue: ConfigureIssue | undefined = issues[0];

  const configureReason = !ready
    ? settled && preview.status === "error"
      ? errorText(preview.error)
      : PUBLISH_COPY.readingReason
    : blocked !== null
      ? blocked
      : firstIssue !== undefined
        ? firstIssue.message
        : lockReason;

  const touch = (fields: readonly ConfigureField[]) => setTouched((prev) => new Set([...prev, ...fields]));

  const openConfigTab = (next: ConfigTab) => {
    touch(CONFIGURE_FIELDS.filter((field) => CONFIGURE_FIELD_TAB[field] === configTab));
    setConfigTab(next);
  };

  const goToIssue = ({ field, tab }: ConfigureIssue) => {
    // 字段可能在另一个分页里：先同步换过去，它的输入框才挂出来
    if (tab !== configTab) flushSync(() => openConfigTab(tab));
    const input = bodyRef.current?.querySelector<HTMLInputElement>(`[data-publish-field="${field}"]`);
    if (input === null || input === undefined) throw new Error(`发布配置里没有「${field}」的输入框`);
    input.focus({ preventScroll: true });
    // 居中而不是刚好露出：说明与错误写在输入框下面，要一起看得到
    input.scrollIntoView({ block: "center", behavior: reduced ? "auto" : "smooth" });
  };

  const {
    step, setStep, submitPublishReason, handlePublish, handleCancelPublish, handleOpenFolder,
    progress, outcome, copiedLink, handleCopyLink,
  } = usePublishTask({
    inst, preview, ready, draft, gameDir, publisher, keyBusy, destination, signPassphrase, lockReason,
    blocked, mountedRef, setSignPassphrase, setActionError,
  });

  const handleClose = () => {
    if (step === "running") return;
    clearPassphrases();
    onClose();
  };

  // 文档讲的是发布前怎样填、发布后怎样上传与分享，所以开头与结束两步都给；发布一步左侧是「上一步」
  const footerStart =
    step === "publish" ? (
      <Button variant="ghost" onClick={() => setStep("configure")}>
        {PUBLISH_COPY.back}
      </Button>
    ) : step === "configure" || step === "done" ? (
      <Button variant="ghost" icon="external" onClick={() => void run(() => actions.openExternal(DOCS_PUBLISH_PACK_URL), PUBLISH_COPY.docsFailed)}>
        {PUBLISH_COPY.docs}
      </Button>
    ) : undefined;

  // 读取中、读取失败与无法发布时，正文已经整块写明原因，底栏不再重复
  const explained = ready && blocked === null;

  const footer =
    step === "configure" ? (
      <>
        {explained && firstIssue !== undefined ? (
          <FootReason flagged={flagged.includes(firstIssue)} onJump={() => goToIssue(firstIssue)}>
            {firstIssue.message}
          </FootReason>
        ) : (
          explained && lockReason !== undefined && <FootReason>{lockReason}</FootReason>
        )}
        <Button variant="ghost" onClick={handleClose}>
          {PUBLISH_COPY.cancel}
        </Button>
        <Button
          variant="primary"
          icon="arrow-right"
          disabledReason={configureReason}
          onClick={() => {
            setActionError(null);
            setStep("publish");
          }}
        >
          {PUBLISH_COPY.nextToPublish}
        </Button>
      </>
    ) : step === "publish" ? (
      <>
        {explained && submitPublishReason !== undefined && <FootReason>{submitPublishReason}</FootReason>}
        <Button variant="ghost" onClick={handleClose}>
          {PUBLISH_COPY.cancel}
        </Button>
        <Button variant="primary" icon="upload" disabledReason={submitPublishReason} onClick={() => void handlePublish()}>
          {PUBLISH_COPY.startPublish}
        </Button>
      </>
    ) : step === "running" ? (
      <Button variant="secondary" onClick={handleCancelPublish}>
        {PUBLISH_COPY.cancelPublish}
      </Button>
    ) : (
      <>
        <Button variant="secondary" icon="folder-open" onClick={handleOpenFolder}>
          {PUBLISH_COPY.openFolder}
        </Button>
        <Button variant="primary" icon="check" onClick={handleClose}>
          {PUBLISH_COPY.doneAction}
        </Button>
      </>
    );

  const restrictedShown = ready && restrictedFileCount(preview.data.files, draft.include, draft.selfHostAll) > 0;
  const layoutKey = `${gate.view}:${preview.status}:${step}:${configTab}:${filesOpen ? "files" : ""}:${restrictedShown ? "restricted" : ""}:${publisher !== null && publisher.backup_exported ? "ready" : "nokey"}:${firstKeyMode}:${managePanel}`;

  return (
    <Modal
      open
      onClose={handleClose}
      closeOnScrim={false}
      dismissible={step !== "running"}
      title={PUBLISH_COPY.title}
      icon="upload"
      subtitle={[inst.name, inst.mcVersion, loader].filter((part) => part !== null && part !== "").join(" · ")}
      size="lg"
      footerStart={footerStart}
      footer={footer}
      layoutKey={layoutKey}
    >
      <Loadable
        view={gate.view}
        skeleton={
          <div className={styles.reading}>
            <Spinner size={24} decorative />
            <span>{PUBLISH_COPY.reading}</span>
          </div>
        }
        busyLabel={PUBLISH_COPY.reading}
      >
        {() => {
          if (preview.status === "error") {
            return (
              <Callout
                tone="danger"
                announce
                fullText
                action={
                  <Button variant="ghost" size="sm" onClick={preview.reload}>
                    {PUBLISH_COPY.retry}
                  </Button>
                }
              >
                {PUBLISH_COPY.previewError(errorText(preview.error))}
              </Callout>
            );
          }
          if (preview.status !== "ready" || draft === null) {
            throw new Error("发布预览已就绪，但草稿尚未初始化");
          }

          if (preview.data.blocked !== null) {
            return (
              <Callout tone="danger" announce fullText>
                {PUBLISH_COPY.blocked(preview.data.blocked)}
              </Callout>
            );
          }

          if (step === "running" && progress !== null) {
            return <PublishProgress progress={progress} />;
          }

          if (step === "done" && outcome !== null) {
            return <PublishResult outcome={outcome} copiedLink={copiedLink} handleCopyLink={handleCopyLink} />;
          }

          return (
            <div ref={bodyRef} className={styles.body}>
              <div className={styles.stepBar}>
                <div className={styles.stepIndicator}>
                  <Tag tone={step === "configure" ? "accent" : "ok"}>{PUBLISH_COPY.steps.configure}</Tag>
                  <Tag tone={step === "publish" ? "accent" : "neutral"}>{PUBLISH_COPY.steps.publish}</Tag>
                </div>
              </div>

              {step === "configure" ? (
                <ConfigureStep
                  tabsId={configTabsId}
                  tab={configTab}
                  onTab={openConfigTab}
                  compact={compact}
                  preview={preview.data}
                  draft={draft}
                  onDraft={(next) => {
                    touch(CONFIGURE_FIELDS.filter((field) => next[field] !== draft[field]));
                    setDraft(next);
                  }}
                  flagged={flagged}
                  packIdLocked={publisher !== null && publisher.backup_exported}
                  filesOpen={filesOpen}
                  onFilesOpen={setFilesOpen}
                  {...groupForms}
                />
              ) : (
                <PublishKeyAndOutputStep compact={compact} {...keyProps} />
              )}
            </div>
          );
        }}
      </Loadable>
    </Modal>
  );
}
