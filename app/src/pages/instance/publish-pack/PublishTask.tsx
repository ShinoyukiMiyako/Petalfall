import { useEffect, useRef, useState, type RefObject } from "react";
import { Spinner } from "../../../art/Spinner";
import type { InstanceSummary } from "../../../domain/adapt";
import { useRunner } from "../../../shell/useRunner";
import { useShell } from "../../../shell/shell";
import { useLauncherActions } from "../../../state/launcher";
import {
  cancelTask,
  isCancelled,
  onCoreEvent,
  publishPack,
  type CoreEvent,
  type PublishOutcomeDto,
  type PublishPreviewDto,
  type PublisherDto,
} from "../../../state/queries/pack-publish";
import type { ResourceResult } from "../../../state/resource";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Inset } from "../../../ui/Inset";
import { KV } from "../../../ui/KV";
import { ProgressBar } from "../../../ui/ProgressBar";
import { SectionTitle } from "../../../ui/SectionTitle";
import { PUBLISH_COPY } from "../publish-copy";
import styles from "../PublishPackModal.module.css";
import { buildPublishOptions, friendlyErrorMessage, publishSubmitReason, type PublishDraft } from "./draft";

let publishTaskSeq = 0;

function nextPublishTaskId(): string {
  publishTaskSeq += 1;
  return `publish-pack-${Date.now().toString(36)}-${publishTaskSeq}`;
}

type ModalStep = "configure" | "publish" | "running" | "done";

interface ProgressState {
  taskId: string;
  phaseKey: string | null;
  phaseIndex: number;
  phaseCount: number;
  fraction: number | null;
  stage: string;
}

interface PublishTaskOptions {
  inst: InstanceSummary;
  preview: ResourceResult<PublishPreviewDto>;
  ready: boolean;
  draft: PublishDraft | null;
  gameDir: string | null;
  publisher: PublisherDto | null;
  keyBusy: boolean;
  destination: string;
  signPassphrase: string;
  lockReason: string | undefined;
  blocked: string | null;
  mountedRef: RefObject<boolean>;
  setSignPassphrase(value: string): void;
  setActionError(message: string | null): void;
}

export function usePublishTask({
  inst,
  preview,
  ready,
  draft,
  gameDir,
  publisher,
  keyBusy,
  destination,
  signPassphrase,
  lockReason,
  blocked,
  mountedRef,
  setSignPassphrase,
  setActionError,
}: PublishTaskOptions) {
  const { copyText } = useShell();
  const run = useRunner();
  const actions = useLauncherActions();
  const [step, setStep] = useState<ModalStep>("configure");
  const [progress, setProgress] = useState<ProgressState | null>(null);
  const [outcome, setOutcome] = useState<PublishOutcomeDto | null>(null);
  const [copiedLink, setCopiedLink] = useState(false);
  const unlistenRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      unlistenRef.current?.();
      unlistenRef.current = null;
    };
  }, []);

  const submitPublishReason = !ready
    ? PUBLISH_COPY.readingReason
    : keyBusy
      ? PUBLISH_COPY.key.creatingAction
      : publishSubmitReason({
          publisher,
          destination,
          passphrase: signPassphrase,
          gameDir,
          lockReason,
          blocked,
        });

  const handlePublish = async () => {
    if (!ready || preview.status !== "ready" || draft === null || gameDir === null || submitPublishReason !== undefined) return;
    const taskId = nextPublishTaskId();
    const options = buildPublishOptions(draft, preview.data);
    const dest = destination.trim();
    const pass = signPassphrase;

    setActionError(null);
    setStep("running");
    setProgress({
      taskId,
      phaseKey: null,
      phaseIndex: 0,
      phaseCount: 4,
      fraction: null,
      stage: PUBLISH_COPY.running.starting,
    });

    try {
      const unlisten = await onCoreEvent((event: CoreEvent) => {
        if (!mountedRef.current || event.task_id !== taskId) return;
        if (event.kind === "phase") {
          const key = event.plan[event.index] ?? null;
          setProgress((prev) => ({
            taskId,
            phaseKey: key,
            phaseIndex: event.index,
            phaseCount: Math.max(1, event.plan.length),
            fraction: event.plan.length > 0 ? event.index / event.plan.length : null,
            stage: prev?.stage ?? PUBLISH_COPY.running.starting,
          }));
        } else if (event.kind === "stage") {
          setProgress((prev) =>
            prev === null
              ? { taskId, phaseKey: null, phaseIndex: 0, phaseCount: 4, fraction: null, stage: event.message }
              : { ...prev, stage: event.message },
          );
        } else if (event.kind === "download") {
          const batchFraction =
            event.total_bytes !== null && event.total_bytes > 0
              ? Math.min(1, event.bytes / event.total_bytes)
              : event.total > 0
                ? Math.min(1, event.finished / event.total)
                : 0;
          setProgress((prev) => {
            if (prev === null) return prev;
            const stepFraction = (prev.phaseIndex + batchFraction) / Math.max(1, prev.phaseCount);
            return { ...prev, fraction: Math.min(1, stepFraction) };
          });
        }
      });
      unlistenRef.current = unlisten;

      const result = await publishPack({
        taskId,
        gameDir,
        id: inst.id,
        options,
        passphrase: pass,
        destination: dest,
      });
      if (!mountedRef.current) return;
      setSignPassphrase("");
      setOutcome(result);
      setCopiedLink(false);
      setStep("done");
    } catch (error) {
      if (!mountedRef.current) return;
      if (isCancelled(error)) {
        setActionError(null);
        setStep("publish");
        return;
      }
      setActionError(PUBLISH_COPY.errors.publishFailed(friendlyErrorMessage(error)));
      setStep("publish");
    } finally {
      unlistenRef.current?.();
      unlistenRef.current = null;
    }
  };

  const handleCancelPublish = () => {
    if (progress === null) return;
    void cancelTask(progress.taskId);
  };

  const handleCopyLink = async () => {
    if (outcome === null) return;
    const ok = await copyText(outcome.link);
    if (ok && mountedRef.current) setCopiedLink(true);
  };

  const handleOpenFolder = () => {
    if (outcome === null) return;
    void run(() => actions.revealPath(outcome.destination), PUBLISH_COPY.errors.openFolderFailed);
  };

  return {
    step,
    setStep,
    submitPublishReason,
    handlePublish,
    handleCancelPublish,
    handleOpenFolder,
    progress,
    outcome,
    copiedLink,
    handleCopyLink,
  };
}

export function PublishProgress({ progress }: { progress: ProgressState }) {
  const phaseText =
    progress.phaseKey !== null ? (PUBLISH_COPY.running.phaseLabel[progress.phaseKey] ?? progress.phaseKey) : PUBLISH_COPY.running.starting;
  return (
    <div className={styles.runningBox}>
      <div className={styles.runningHeader}>
        <Spinner size={18} decorative />
        <span>{PUBLISH_COPY.running.title}</span>
      </div>
      <ProgressBar value={progress.fraction} track={progress.taskId} label={PUBLISH_COPY.running.progressLabel} />
      <p className={styles.hint}>{phaseText}</p>
      <p className={styles.hint}>{progress.stage}</p>
    </div>
  );
}

interface PublishResultProps {
  outcome: PublishOutcomeDto;
  copiedLink: boolean;
  handleCopyLink(): Promise<void>;
}

export function PublishResult({ outcome, copiedLink, handleCopyLink }: PublishResultProps) {
  return (
    <div className={styles.body}>
      <Callout tone="ok" announce fullText>
        {PUBLISH_COPY.done.banner(outcome.epoch, outcome.serial)}
      </Callout>
      <Inset as="section">
        <KV
          rows={[
            { label: PUBLISH_COPY.done.destinationLabel, value: outcome.destination },
            { label: PUBLISH_COPY.done.newFilesLabel, value: PUBLISH_COPY.done.newFilesValue(outcome.new_files, outcome.new_bytes) },
            { label: PUBLISH_COPY.done.platformFilesLabel, value: PUBLISH_COPY.done.fileCount(outcome.platform_files) },
            { label: PUBLISH_COPY.done.ownerFilesLabel, value: PUBLISH_COPY.done.fileCount(outcome.owner_files) },
          ]}
        />
      </Inset>
      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.done.linkTitle}</SectionTitle>
        <div className={styles.linkBox}>
          <span className={styles.mono}>{outcome.link}</span>
          <Button variant="secondary" size="sm" icon={copiedLink ? "check" : "copy"} onClick={() => void handleCopyLink()}>
            {copiedLink ? PUBLISH_COPY.copiedLink : PUBLISH_COPY.copyLink}
          </Button>
        </div>
      </section>
      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.done.uploadOrderTitle}</SectionTitle>
        <ol className={styles.uploadSteps}>
          <li>{PUBLISH_COPY.done.uploadStep1}</li>
          <li>{PUBLISH_COPY.done.uploadStep2}</li>
          <li>{PUBLISH_COPY.done.uploadStep3}</li>
        </ol>
      </section>
    </div>
  );
}
