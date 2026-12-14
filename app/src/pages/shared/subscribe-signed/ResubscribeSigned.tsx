// 使用新链接重新订阅确认页：冻结 ResubscribeSignedProps 签名供实例整合包卡片挂载。
// 玩家粘贴新链接并核对并排显示的新旧签名者、主机、文件来源与风险提示后，保留实例与归属记录并更换订阅绑定。

import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import type { SignedStatusDto } from "../../../domain/adapt";
import { DOCS_SUBSCRIBE_SIGNED_URL } from "../../../lib/app-info";
import { useRunner } from "../../../shell/useRunner";
import { describeError } from "../../../state/errors";
import { useLauncherActions } from "../../../state/launcher";
import {
  isSignedPreviewStaleError,
  previewSignedResubscribe,
  resubscribeSigned,
  type SignedResubscribePreviewDto,
} from "../../../state/queries/pack-signed";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Field } from "../../../ui/Field";
import { AUTOFOCUS_ATTR, Modal } from "../../../ui/Modal";
import { Tag } from "../../../ui/Tag";
import { TextInput } from "../../../ui/TextInput";
import { ThirdPartyText } from "../ThirdPartyText";
import { SUBSCRIBE_SIGNED_COPY } from "./copy";
import { isSignedSubscriptionLink, signersDiffer } from "./model";
import { SignedPreviewBody } from "./SubscribeSigned";
import styles from "./subscribe-signed.module.css";

export interface ResubscribeSignedProps {
  instanceId: string;
  open: boolean;
  onClose(): void;
  onCompleted?(status: SignedStatusDto): void;
}

export function ResubscribeSigned({ instanceId, open, onClose, onCompleted }: ResubscribeSignedProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const formId = useId();
  const [link, setLink] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const [fetching, setFetching] = useState(false);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const [preview, setPreview] = useState<SignedResubscribePreviewDto | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [stale, setStale] = useState(false);

  const requestSeq = useRef(0);

  useEffect(() => {
    if (!open) {
      requestSeq.current += 1;
      setFetching(false);
      return;
    }
    requestSeq.current += 1;
    setLink("");
    setInputError(null);
    setFetching(false);
    setFetchError(null);
    setPreview(null);
    setSubmitting(false);
    setSubmitError(null);
    setStale(false);
  }, [open, instanceId]);

  const close = () => {
    if (submitting) return;
    requestSeq.current += 1;
    setFetching(false);
    onClose();
  };

  const fetchPreview = async (targetLink: string) => {
    const seq = ++requestSeq.current;
    setFetching(true);
    setPreview(null);
    setInputError(null);
    setFetchError(null);
    setSubmitError(null);
    setStale(false);
    try {
      const result = await previewSignedResubscribe(instanceId, targetLink);
      if (seq !== requestSeq.current) return;
      setFetching(false);
      setPreview(result);
    } catch (error) {
      if (seq !== requestSeq.current) return;
      setFetching(false);
      setFetchError(describeError(error));
    }
  };

  const submitLink = (event?: FormEvent) => {
    event?.preventDefault();
    if (fetching) return;
    const trimmed = link.trim();
    if (trimmed === "") {
      setInputError(SUBSCRIBE_SIGNED_COPY.resubscribeEmptyError);
      setFetchError(null);
      return;
    }
    if (!isSignedSubscriptionLink(trimmed)) {
      setInputError(SUBSCRIBE_SIGNED_COPY.resubscribeNotSignedError);
      setFetchError(null);
      return;
    }
    void fetchPreview(trimmed);
  };

  const confirm = async () => {
    if (preview === null || submitting || fetching) return;
    const trimmed = link.trim();
    setSubmitting(true);
    setSubmitError(null);
    setStale(false);
    try {
      const status = await resubscribeSigned(instanceId, trimmed, preview.next.digest);
      setSubmitting(false);
      onCompleted?.(status);
      onClose();
    } catch (error) {
      setSubmitting(false);
      if (isSignedPreviewStaleError(error)) {
        setStale(true);
        setSubmitError(SUBSCRIBE_SIGNED_COPY.staleHint);
        return;
      }
      setSubmitError(describeError(error));
    }
  };

  const step = preview === null ? "input" : "confirm";
  const changed = preview !== null && signersDiffer(preview.old_signer, preview.next.signer);
  const layoutKey = `${step}:${fetchError !== null}:${submitError !== null}`;

  const footer =
    step === "input" ? (
      <div className={styles.footer}>
        <Button variant="ghost" onClick={close}>
          {SUBSCRIBE_SIGNED_COPY.cancel}
        </Button>
        <Button type="submit" form={formId} variant="primary" icon="link" loading={fetching} disabled={link.trim() === ""}>
          {fetching ? SUBSCRIBE_SIGNED_COPY.resubscribeFetching : SUBSCRIBE_SIGNED_COPY.resubscribeNext}
        </Button>
      </div>
    ) : (
      <div className={styles.footer}>
        <Button
          variant="ghost"
          disabled={submitting}
          onClick={() => {
            setPreview(null);
            setSubmitError(null);
            setStale(false);
          }}
        >
          {SUBSCRIBE_SIGNED_COPY.backToInput}
        </Button>
        <Button variant="ghost" disabled={submitting} onClick={close}>
          {SUBSCRIBE_SIGNED_COPY.cancel}
        </Button>
        {stale && (
          <Button variant="secondary" icon="refresh" disabled={fetching} onClick={() => void fetchPreview(link.trim())}>
            {SUBSCRIBE_SIGNED_COPY.reloadPreview}
          </Button>
        )}
        <Button variant="primary" icon="shield" loading={submitting} disabled={submitting || fetching} onClick={() => void confirm()}>
          {submitting ? SUBSCRIBE_SIGNED_COPY.resubscribing : SUBSCRIBE_SIGNED_COPY.confirmResubscribe}
        </Button>
      </div>
    );

  return (
    <Modal
      open={open}
      onClose={close}
      title={SUBSCRIBE_SIGNED_COPY.resubscribeTitle}
      icon="shield"
      size={step === "confirm" ? "lg" : "md"}
      closeOnScrim={false}
      dismissible={!submitting}
      layoutKey={layoutKey}
      requestKey={step}
      footerStart={
        <Button variant="ghost" icon="external" onClick={() => void run(() => actions.openExternal(DOCS_SUBSCRIBE_SIGNED_URL), SUBSCRIBE_SIGNED_COPY.docsFailed)}>
          {SUBSCRIBE_SIGNED_COPY.docs}
        </Button>
      }
      footer={footer}
    >
      {step === "input" ? (
        <form id={formId} className={styles.form} onSubmit={submitLink} noValidate>
          <p className={styles.desc}>{SUBSCRIBE_SIGNED_COPY.resubscribeInputDesc}</p>
          <Field label={SUBSCRIBE_SIGNED_COPY.resubscribeInputLabel} error={inputError ?? undefined} reserve>
            <TextInput
              size="sm"
              value={link}
              invalid={inputError !== null}
              disabled={fetching}
              placeholder={SUBSCRIBE_SIGNED_COPY.resubscribeInputPlaceholder}
              onChange={(next) => {
                setLink(next);
                if (inputError !== null) setInputError(null);
                if (fetchError !== null) setFetchError(null);
              }}
              {...{ [AUTOFOCUS_ATTR]: "" }}
            />
          </Field>
          <Appear>
            {fetchError !== null && (
              <Callout key="fetch-error" tone="danger" fullText announce>
                <span className={styles.errorTitle}>{SUBSCRIBE_SIGNED_COPY.previewFailedTitle}</span>
                <span className={styles.errorBody}>{fetchError}</span>
              </Callout>
            )}
          </Appear>
        </form>
      ) : preview !== null ? (
        <div className={styles.body}>
          <section className={styles.signerCompare} aria-label={SUBSCRIBE_SIGNED_COPY.signerSection}>
            <div className={styles.signerCard} data-testid="old-signer-card">
              <div className={styles.signerCardTitle}>
                <span>{SUBSCRIBE_SIGNED_COPY.oldSignerLabel}</span>
              </div>
              <span className={styles.mono}>{preview.old_signer.fingerprint}</span>
              <ThirdPartyText text={preview.old_manifest_url} field="path" className={styles.monoMuted} />
            </div>
            <div className={styles.signerCard} data-testid="new-signer-card">
              <div className={styles.signerCardTitle}>
                <span>{SUBSCRIBE_SIGNED_COPY.newSignerLabel}</span>
                <Tag size="sm" tone={changed ? "warn" : "neutral"}>
                  {changed ? SUBSCRIBE_SIGNED_COPY.signerChangedTag : SUBSCRIBE_SIGNED_COPY.signerSameTag}
                </Tag>
              </div>
              <span className={styles.mono}>{preview.next.signer.fingerprint}</span>
              <ThirdPartyText text={preview.next.manifest_url} field="path" className={styles.monoMuted} />
            </div>
          </section>

          <Callout tone="info" fullText>
            {SUBSCRIBE_SIGNED_COPY.resubscribeKeepNote}
          </Callout>

          <SignedPreviewBody preview={preview.next} showSigner={false} />

          <Appear>
            {submitError !== null && (
              <Callout key="submit-error" tone="danger" fullText announce>
                <span className={styles.errorTitle}>{SUBSCRIBE_SIGNED_COPY.resubscribeFailedTitle}</span>
                <span className={styles.errorBody}>{submitError}</span>
              </Callout>
            )}
          </Appear>
        </div>
      ) : null}
    </Modal>
  );
}
