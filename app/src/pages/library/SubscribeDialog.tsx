// 订阅整合包：粘贴 Modrinth 或 CurseForge 的工程页或版本页链接，或服主提供的服务器整合包订阅链接（带 #petalfall-key=）。
// 服务器整合包订阅链接直接转交签名整合包确认页；平台链接解析后核对是否已有同工程实例。
// 没有同工程实例时直接带订阅上下文打开发现页详情预览；已有同工程实例时给出「让现有实例跟随」与「另建一个」二选一。

import { motion } from "framer-motion";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { PACK_LINK_COPY } from "../../copy/pack-follow";
import type { Platform } from "../../domain/types";
import { tabPanel } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { useNav } from "../../shell/shell";
import { describeError } from "../../state/errors";
import { useLauncherSelector } from "../../state/launcher";
import { requestAutoFollow } from "../../state/pack-gate";
import { packLinkInvalidReason, readPackLinkPreview, requestModpackVersion, type PackLinkPreviewDto } from "../../state/queries/pack-link";
import type { DiscoverSubscribe } from "../../state/route";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Field } from "../../ui/Field";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { Select } from "../../ui/Select";
import { Tag } from "../../ui/Tag";
import { TextInput } from "../../ui/TextInput";
import { isSignedSubscriptionLink, lacksSignerKey } from "../shared/subscribe-signed/model";
import { ThirdPartyText } from "../shared/ThirdPartyText";
import styles from "./SubscribeDialog.module.css";

const PLATFORM_NAME: Readonly<Record<Platform, string>> = {
  modrinth: "Modrinth",
  curseforge: "CurseForge",
};

export interface SubscribeDialogProps {
  open: boolean;
  /** 从路由（例如窗口拖入链接）预填的链接；打开或更新时填入输入框。 */
  initialUrl?: string | null;
  onClose: () => void;
  /** 识别到自托管签名清单链接（带 #petalfall-key=）时转入签名整合包确认页。 */
  onSignedLink?: (url: string) => void;
}

function subscribeContextOf(preview: PackLinkPreviewDto): DiscoverSubscribe {
  return {
    url: preview.input_url,
    versionId: preview.version_id,
    packHash: preview.pack_hash_prefix,
    follow: preview.version_id === null ? "auto" : "prompt",
  };
}

export function SubscribeDialog({ open, initialUrl = null, onClose, onSignedLink }: SubscribeDialogProps) {
  const instances = useLauncherSelector((s) => s.instances);
  const nav = useNav();
  const formId = useId();
  const [url, setUrl] = useState(() => initialUrl ?? "");
  const [resolving, setResolving] = useState(false);
  const [inputError, setInputError] = useState<string | null>(null);
  const [resolveError, setResolveError] = useState<string | null>(null);
  const [preview, setPreview] = useState<PackLinkPreviewDto | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const requestSeq = useRef(0);
  const wasOpen = useRef(false);
  const lastInitial = useRef<string | null>(initialUrl);

  // 打开或收到新的预填链接时重置表单与旧的解析态，避免上一次的错误或二选一残留
  useEffect(() => {
    if (!open) {
      if (wasOpen.current) {
        wasOpen.current = false;
        requestSeq.current += 1;
        setResolving(false);
      }
      return;
    }
    const opening = !wasOpen.current;
    const prefillChanged = initialUrl !== null && initialUrl !== lastInitial.current;
    wasOpen.current = true;
    lastInitial.current = initialUrl;
    if (opening || prefillChanged) {
      requestSeq.current += 1;
      setUrl(initialUrl ?? "");
      setResolving(false);
      // 拖进来的订阅链接缺了密钥那一段时打开就说明，不等再点一次；手动粘贴的在提交后由后端给出同一句
      setInputError(initialUrl !== null && lacksSignerKey(initialUrl) ? PACK_LINK_COPY.error.unknown_host : null);
      setResolveError(null);
      setPreview(null);
      setSelectedId(null);
    }
  }, [open, initialUrl]);

  const matching = useMemo(() => {
    if (preview === null) return [];
    return instances.filter((inst) => inst.modpack !== null && inst.modpack.platform === preview.platform && inst.modpack.projectId === preview.project_id);
  }, [instances, preview]);

  const targetId = selectedId !== null && matching.some((inst) => inst.id === selectedId) ? selectedId : matching[0]?.id ?? null;

  const close = () => {
    requestSeq.current += 1;
    setResolving(false);
    setInputError(null);
    setResolveError(null);
    setPreview(null);
    setSelectedId(null);
    onClose();
  };

  const openDetail = (resolved: PackLinkPreviewDto) => {
    close();
    nav.go({
      page: "discover",
      kind: "modpack",
      open: { platform: resolved.platform, projectId: resolved.project_id },
      subscribe: subscribeContextOf(resolved),
    });
  };

  const followExisting = () => {
    if (preview === null || targetId === null || preview.pack_hash_matches === false) return;
    if (preview.version_id === null) {
      requestAutoFollow(targetId);
    } else {
      requestModpackVersion(targetId, {
        versionId: preview.version_id,
        versionLabel: preview.version_label,
        packHash: preview.pack_hash_prefix,
      });
    }
    close();
    nav.go({ page: "instance", id: targetId, tab: "overview" });
  };

  const submit = async (event?: FormEvent) => {
    event?.preventDefault();
    if (resolving) return;
    const trimmed = url.trim();
    if (trimmed === "") {
      setInputError(PACK_LINK_COPY.error.not_url);
      setResolveError(null);
      return;
    }
    if (isSignedSubscriptionLink(trimmed) && onSignedLink !== undefined) {
      close();
      onSignedLink(trimmed);
      return;
    }
    const seq = ++requestSeq.current;
    setResolving(true);
    setInputError(null);
    setResolveError(null);
    try {
      const resolved = await readPackLinkPreview(trimmed);
      if (seq !== requestSeq.current) return;
      setResolving(false);
      const existing = instances.filter(
        (inst) => inst.modpack !== null && inst.modpack.platform === resolved.platform && inst.modpack.projectId === resolved.project_id,
      );
      if (existing.length === 0) {
        openDetail(resolved);
        return;
      }
      setPreview(resolved);
      setSelectedId(existing[0].id);
    } catch (error) {
      if (seq !== requestSeq.current) return;
      setResolving(false);
      const reason = packLinkInvalidReason(error);
      if (reason === "signed_subscription" && onSignedLink !== undefined) {
        close();
        onSignedLink(trimmed);
        return;
      }
      if (reason !== null) {
        setInputError(PACK_LINK_COPY.error[reason]);
      } else {
        setResolveError(describeError(error));
      }
    }
  };

  const step = preview !== null && matching.length > 0 ? "existing" : "input";
  const hashMismatch = preview !== null && preview.pack_hash_matches === false;
  const hashPending = preview !== null && preview.pack_hash_prefix !== null && preview.pack_hash_matches === null;
  const layoutKey = step === "existing" ? `existing:${matching.length}:${hashMismatch}:${hashPending}` : `input:${resolveError !== null}`;

  const footer =
    step === "existing" ? (
      <div key="existing" className={styles.footer}>
        <Button variant="ghost" onClick={close}>
          {PACK_LINK_COPY.cancel}
        </Button>
        <Button variant="secondary" onClick={() => preview !== null && openDetail(preview)}>
          {PACK_LINK_COPY.createNew}
        </Button>
        <Button variant="primary" disabled={targetId === null || hashMismatch} onClick={followExisting}>
          {PACK_LINK_COPY.followExisting}
        </Button>
      </div>
    ) : (
      <div key="input" className={styles.footer}>
        <Button variant="ghost" onClick={close}>
          {PACK_LINK_COPY.cancel}
        </Button>
        <Button type="submit" form={formId} variant="primary" icon="link" loading={resolving} disabled={url.trim() === ""}>
          {resolving ? PACK_LINK_COPY.resolving : PACK_LINK_COPY.submit}
        </Button>
      </div>
    );

  return (
    <Modal
      open={open}
      onClose={close}
      title={PACK_LINK_COPY.dialogTitle}
      icon="link"
      size="md"
      closeOnScrim={false}
      layoutKey={layoutKey}
      requestKey={step}
      footer={footer}
    >
      <Step step={step}>
        {step === "existing" && preview !== null ? (
          <ExistingChoice
            preview={preview}
            matching={matching.map((inst) => ({ id: inst.id, name: inst.name }))}
            selectedId={targetId}
            onSelect={setSelectedId}
          />
        ) : (
          <LinkInputStep
            formId={formId}
            url={url}
            inputError={inputError}
            resolveError={resolveError}
            resolving={resolving}
            onUrl={(next) => {
              setUrl(next);
              if (inputError !== null) setInputError(null);
              if (resolveError !== null) setResolveError(null);
            }}
            onSubmit={submit}
          />
        )}
      </Step>
    </Modal>
  );
}

function Step({ step, children }: { step: "input" | "existing"; children: ReactNode }) {
  const mounted = useMounted();
  return (
    <motion.div key={step} variants={tabPanel} initial={mounted.current ? "hidden" : false} animate="show">
      {children}
    </motion.div>
  );
}

interface LinkInputStepProps {
  formId: string;
  url: string;
  inputError: string | null;
  resolveError: string | null;
  resolving: boolean;
  onUrl: (next: string) => void;
  onSubmit: (event: FormEvent) => void;
}

function LinkInputStep({ formId, url, inputError, resolveError, resolving, onUrl, onSubmit }: LinkInputStepProps) {
  const reflow = useReflow<HTMLFormElement>();
  return (
    <form id={formId} ref={reflow} className={styles.form} onSubmit={onSubmit} noValidate>
      <p className={styles.desc}>{PACK_LINK_COPY.dialogDesc}</p>
      <Field label={PACK_LINK_COPY.inputLabel} error={inputError ?? undefined} reserve>
        <TextInput
          size="sm"
          value={url}
          onChange={onUrl}
          placeholder={PACK_LINK_COPY.inputPlaceholder}
          invalid={inputError !== null}
          disabled={resolving}
          {...{ [AUTOFOCUS_ATTR]: "" }}
        />
      </Field>
      <Appear>
        {resolveError !== null && (
          <Callout key="resolve-error" tone="danger" fullText announce>
            <span className={styles.errorTitle}>{PACK_LINK_COPY.resolveFailed}</span>
            <span className={styles.errorBody}>{resolveError}</span>
          </Callout>
        )}
      </Appear>
    </form>
  );
}

interface ExistingChoiceProps {
  preview: PackLinkPreviewDto;
  matching: readonly { id: string; name: string }[];
  selectedId: string | null;
  onSelect: (id: string) => void;
}

function ExistingChoice({ preview, matching, selectedId, onSelect }: ExistingChoiceProps) {
  const body = matching.length === 1 ? PACK_LINK_COPY.existingBody(matching[0].name) : PACK_LINK_COPY.existingMultiBody(matching.length);
  const hashMismatch = preview.pack_hash_matches === false;
  const hashPending = preview.pack_hash_prefix !== null && preview.pack_hash_matches === null;
  return (
    <div className={styles.body}>
      <div className={styles.packSummary}>
        <span className={styles.packTitle}>
          <ThirdPartyText text={preview.title} field="project_name" />
        </span>
        <span className={styles.packMeta}>
          <Tag size="sm" tone="outline">
            {PLATFORM_NAME[preview.platform]}
          </Tag>
          {preview.version_label !== null && (
            <Tag size="sm" tone="neutral">
              <ThirdPartyText text={preview.version_label} field="version" />
            </Tag>
          )}
        </span>
      </div>
      {hashMismatch && (
        <Callout tone="danger" fullText announce>
          <span className={styles.errorTitle}>{PACK_LINK_COPY.hashMismatchTitle}</span>
          <span className={styles.errorBody}>{PACK_LINK_COPY.hashMismatchBody}</span>
        </Callout>
      )}
      {hashPending && (
        <Callout tone="warn" fullText>
          {PACK_LINK_COPY.hashPendingExistingNote}
        </Callout>
      )}
      <Callout tone="info" fullText>
        <span className={styles.errorTitle}>{PACK_LINK_COPY.existingTitle}</span>
        <span className={styles.errorBody}>{body}</span>
      </Callout>
      {matching.length > 1 && (
        <Field label={PACK_LINK_COPY.existingSelectLabel}>
          <Select<string>
            size="sm"
            block
            value={selectedId}
            onChange={onSelect}
            options={matching.map((inst) => ({ value: inst.id, label: inst.name }))}
            ariaLabel={PACK_LINK_COPY.existingSelectLabel}
            {...{ [AUTOFOCUS_ATTR]: "" }}
          />
        </Field>
      )}
      {!hashMismatch && <p className={styles.note}>{preview.version_id === null ? PACK_LINK_COPY.followAutoNote : PACK_LINK_COPY.followPromptNote}</p>}
    </div>
  );
}
