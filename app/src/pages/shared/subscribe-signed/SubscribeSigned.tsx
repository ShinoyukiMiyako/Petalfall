// 自托管签名整合包首次订阅确认页：宿主绘制、不可跳过、不提供不再询问选项。
// 展示服主提供的名称与说明、签名者指纹、非平台主机（含不加密与局域网标记）、游戏环境与推荐值、
// 按来源分开的文件统计与全部服主自供 jar、可选组、固定服务器、更新方式以及固定风险提示。

import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { formatBytes } from "../../../domain/format";
import { thirdPartyPlain } from "../../../domain/third-party-text";
import { useNav, useShell } from "../../../shell/shell";
import { describeError } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { invalidate } from "../../../state/resource";
import {
  cancelSignedSubscribeTask,
  isSignedPreviewStaleError,
  isSignedSubscribeCancelled,
  previewSignedSubscription,
  subscribeSigned,
  type SignedMode,
  type SignedPreviewDto,
} from "../../../state/queries/pack-signed";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Field } from "../../../ui/Field";
import { AUTOFOCUS_ATTR, Modal } from "../../../ui/Modal";
import { RadioTile, type RadioTileOption } from "../../../ui/RadioTile";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { TextInput } from "../../../ui/TextInput";
import { ThirdPartyText } from "../ThirdPartyText";
import { SUBSCRIBE_SIGNED_COPY } from "./copy";
import {
  buildSummaryModel,
  canConfirmSubscribe,
  initialSelection,
  restrictedFilesForSelection,
  toggleGroup,
  toggleServer,
  validateSubscribeName,
  type SignedSelection,
} from "./model";
import styles from "./subscribe-signed.module.css";

const MODE_OPTIONS: readonly RadioTileOption<SignedMode>[] = [
  { value: "auto", title: SUBSCRIBE_SIGNED_COPY.modeAutoTitle, description: SUBSCRIBE_SIGNED_COPY.modeAutoDesc },
  { value: "ask", title: SUBSCRIBE_SIGNED_COPY.modeAskTitle, description: SUBSCRIBE_SIGNED_COPY.modeAskDesc },
];

let subscribeTaskSeq = 0;
function nextTaskId(): string {
  subscribeTaskSeq += 1;
  return `subscribe-signed-${Date.now()}-${subscribeTaskSeq}`;
}

export interface SignedPreviewBodyProps {
  preview: SignedPreviewDto;
  /** 隐藏单签名者区块（重新订阅页已并排展示新旧签名者时传 false）。 */
  showSigner?: boolean;
}

/** 首次订阅与重新订阅共用的只读核对正文。 */
export function SignedPreviewBody({ preview, showSigner = true }: SignedPreviewBodyProps) {
  const summary = useMemo(() => buildSummaryModel(preview), [preview]);

  return (
    <div className={styles.body}>
      {preview.release.expired && (
        <Callout tone="warn" fullText>
          {SUBSCRIBE_SIGNED_COPY.expiredWarning(preview.release.valid_until)}
        </Callout>
      )}

      <section className={styles.packCard} aria-label={SUBSCRIBE_SIGNED_COPY.ownerAuthoredNote}>
        <div className={styles.packHead}>
          <span className={styles.packName}>
            <ThirdPartyText text={preview.pack.name} field="project_name" />
          </span>
          <span className={styles.packMeta}>
            {SUBSCRIBE_SIGNED_COPY.releaseMeta(
              preview.release.epoch,
              preview.release.serial,
              preview.release.version === null ? null : thirdPartyPlain(preview.release.version, "version"),
            )}
          </span>
        </div>
        <p className={styles.authoredNote}>{SUBSCRIBE_SIGNED_COPY.ownerAuthoredNote}</p>
        {preview.pack.summary !== null && preview.pack.summary.trim() !== "" && (
          <p className={styles.packText}>
            <ThirdPartyText text={preview.pack.summary} field="version_name" />
          </p>
        )}
        {preview.release.notes !== null && preview.release.notes.trim() !== "" && (
          <p className={styles.packText}>
            <ThirdPartyText text={preview.release.notes} field="version_name" />
          </p>
        )}
        {preview.pack.homepage !== null && preview.pack.homepage.trim() !== "" && (
          <div className={styles.packText}>
            <span>{SUBSCRIBE_SIGNED_COPY.homepageLabel}：</span>
            <ThirdPartyText text={preview.pack.homepage} field="path" className={styles.monoMuted} />
          </div>
        )}
      </section>

      {showSigner && (
        <section className={styles.section}>
          <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.signerSection}</h3>
          <div className={styles.infoBox}>
            <span className={styles.mono} data-testid="signer-fingerprint">
              {preview.signer.fingerprint}
            </span>
            <span className={styles.monoMuted}>
              {SUBSCRIBE_SIGNED_COPY.manifestUrlLabel}：
              <ThirdPartyText text={preview.manifest_url} field="path" className={styles.monoMuted} />
            </span>
          </div>
        </section>
      )}

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.hostsSection}</h3>
        {summary.hasUnencryptedHost && (
          <Callout tone="warn" fullText>
            {SUBSCRIBE_SIGNED_COPY.unencryptedWarning}
          </Callout>
        )}
        {preview.hosts.length === 0 ? (
          <p className={styles.packText}>{SUBSCRIBE_SIGNED_COPY.noExtraHosts}</p>
        ) : (
          <ul className={styles.list}>
            {preview.hosts.map((host) => (
              <li key={`${host.role}:${host.host}`} className={styles.hostRow}>
                <span className={styles.mono}>{host.host}</span>
                <span className={styles.tags}>
                  <Tag size="sm" tone="neutral">
                    {SUBSCRIBE_SIGNED_COPY.hostRole[host.role]}
                  </Tag>
                  {!host.encrypted && (
                    <Tag size="sm" tone="warn">
                      {SUBSCRIBE_SIGNED_COPY.hostUnencryptedTag}
                    </Tag>
                  )}
                  {host.lan && (
                    <Tag size="sm" tone="info">
                      {SUBSCRIBE_SIGNED_COPY.hostLanTag}
                    </Tag>
                  )}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.environmentSection}</h3>
        <div className={styles.infoBox}>
          <span className={styles.packText}>
            {SUBSCRIBE_SIGNED_COPY.gameLabel}：{preview.minecraft} · {summary.loaderLabel}
          </span>
          {summary.hasRecommendation && (
            <span className={styles.tags}>
              {preview.recommended.memory_mb !== null && (
                <Tag size="sm" tone="outline">
                  {SUBSCRIBE_SIGNED_COPY.recommendedMemory(preview.recommended.memory_mb)}
                </Tag>
              )}
              {preview.recommended.java_major !== null && (
                <Tag size="sm" tone="outline">
                  {SUBSCRIBE_SIGNED_COPY.recommendedJava(preview.recommended.java_major)}
                </Tag>
              )}
            </span>
          )}
        </div>
      </section>

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.filesSection}</h3>
        {!preview.platform_checked && (
          <Callout tone="warn" fullText>
            {SUBSCRIBE_SIGNED_COPY.platformUncheckedWarning}
          </Callout>
        )}
        <div className={styles.statsGrid}>
          <div className={styles.statCard}>
            <span className={styles.statLabel}>{SUBSCRIBE_SIGNED_COPY.platformFilesLabel}</span>
            <span className={styles.statValue}>
              {SUBSCRIBE_SIGNED_COPY.fileStats(preview.platform_files.count, preview.platform_files.bytes)}
            </span>
          </div>
          <div className={styles.statCard}>
            <span className={styles.statLabel}>{SUBSCRIBE_SIGNED_COPY.ownerFilesLabel}</span>
            <span className={styles.statValue}>
              {SUBSCRIBE_SIGNED_COPY.fileStats(preview.owner_files.count, preview.owner_files.bytes)}
            </span>
          </div>
        </div>
        {summary.hasOwnerJars ? (
          <div className={styles.section}>
            <span className={styles.authoredNote}>{SUBSCRIBE_SIGNED_COPY.ownerJarsHeading(preview.owner_files.jars.length)}</span>
            <ul className={styles.jarList} data-testid="owner-jars-list">
              {preview.owner_files.jars.map((jar) => {
                const groupName = jar.group === null ? null : summary.groupNameById.get(jar.group) ?? jar.group;
                return (
                  <li key={jar.path} className={styles.jarRow}>
                    <span className={styles.jarPath}>
                      <ThirdPartyText text={jar.path} field="path" />
                    </span>
                    <span className={styles.jarMeta}>
                      {groupName !== null && (
                        <Tag size="sm" tone="neutral">
                          <ThirdPartyText text={groupName} field="version_name" />
                        </Tag>
                      )}
                      <span>{formatBytes(jar.size)}</span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : (
          <p className={styles.authoredNote}>{SUBSCRIBE_SIGNED_COPY.noOwnerJars}</p>
        )}
      </section>

      <Callout tone="warn" icon="alert" fullText>
        {SUBSCRIBE_SIGNED_COPY.trustWarning}
      </Callout>
    </div>
  );
}

export interface SubscribeSignedProps {
  open: boolean;
  link: string | null;
  onClose(): void;
  onSubscribed?(instanceId: string): void;
}

export function SubscribeSigned({ open, link, onClose, onSubscribed }: SubscribeSignedProps) {
  const instances = useLauncherSelector((s) => s.instances);
  const gameDir = useLauncherSelector((s) => s.settings?.gameDir ?? null);
  // 设置还没读到时按关着算：宁可多问一次，也不让订阅在后端因这项设置被拒
  const restrictedDownloads = useLauncherSelector((s) => s.settings !== null && s.settings.downloadRestrictedCurseforgeFiles);
  const actions = useLauncherActions();
  const nav = useNav();
  const shell = useShell();
  const nameFieldId = useId();

  const [loading, setLoading] = useState(false);
  const [preview, setPreview] = useState<SignedPreviewDto | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [selection, setSelection] = useState<SignedSelection>({ name: "", groups: [], pinServers: [], mode: "auto" });
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [stale, setStale] = useState(false);

  const requestSeq = useRef(0);
  const activeTaskId = useRef<string | null>(null);

  const existingIds = useMemo(() => instances.map((inst) => inst.id), [instances]);
  const nameError = useMemo(() => {
    if (preview === null) return null;
    return validateSubscribeName(selection.name, existingIds);
  }, [preview, selection.name, existingIds]);

  const loadPreview = useCallback((targetLink: string) => {
    const seq = ++requestSeq.current;
    setLoading(true);
    setPreview(null);
    setPreviewError(null);
    setSubmitError(null);
    setStale(false);
    previewSignedSubscription(targetLink).then(
      (result) => {
        if (seq !== requestSeq.current) return;
        setLoading(false);
        setPreview(result);
        setSelection(initialSelection(result));
      },
      (error: unknown) => {
        if (seq !== requestSeq.current) return;
        setLoading(false);
        setPreview(null);
        setPreviewError(describeError(error));
      },
    );
  }, []);

  useEffect(() => {
    if (!open || link === null) {
      requestSeq.current += 1;
      setLoading(false);
      return;
    }
    setPreview(null);
    setPreviewError(null);
    setSubmitError(null);
    setStale(false);
    setSubmitting(false);
    loadPreview(link);
  }, [open, link, loadPreview]);

  const close = () => {
    if (submitting) return;
    requestSeq.current += 1;
    setLoading(false);
    onClose();
  };

  const cancelActive = () => {
    const taskId = activeTaskId.current;
    if (taskId !== null) void cancelSignedSubscribeTask(taskId);
  };

  const confirm = async () => {
    if (preview === null || link === null || gameDir === null || nameError !== null || submitting || loading) return;
    const restrictedCount = restrictedFilesForSelection(preview, selection.groups);
    const needsRestrictedSetting = restrictedCount > 0 && !restrictedDownloads;
    if (needsRestrictedSetting) {
      const enable = await shell.confirm({
        title: SUBSCRIBE_SIGNED_COPY.restrictedConfirm.title,
        body: SUBSCRIBE_SIGNED_COPY.restrictedConfirm.body(restrictedCount),
        confirmLabel: SUBSCRIBE_SIGNED_COPY.restrictedConfirm.confirm,
        cancelLabel: SUBSCRIBE_SIGNED_COPY.cancel,
      });
      if (!enable) return;
    }
    setSubmitting(true);
    setSubmitError(null);
    setStale(false);
    if (needsRestrictedSetting) {
      try {
        await actions.updateSettings({ downloadRestrictedCurseforgeFiles: true });
      } catch (error) {
        setSubmitting(false);
        setSubmitError(describeError(error));
        return;
      }
    }
    const taskId = nextTaskId();
    activeTaskId.current = taskId;
    try {
      const outcome = await subscribeSigned({
        taskId,
        gameDir,
        link,
        digest: preview.digest,
        name: selection.name.trim(),
        groups: selection.groups,
        pinServers: selection.pinServers,
        mode: selection.mode,
      });
      activeTaskId.current = null;
      setSubmitting(false);
      await actions.refreshInstances();
      if (selection.pinServers.length > 0) invalidate("servers");
      actions.toast("success", SUBSCRIBE_SIGNED_COPY.subscribedToast(outcome.instance_id));
      onClose();
      if (onSubscribed !== undefined) onSubscribed(outcome.instance_id);
      else nav.go({ page: "instance", id: outcome.instance_id, tab: "overview" });
    } catch (error) {
      activeTaskId.current = null;
      setSubmitting(false);
      if (isSignedSubscribeCancelled(error)) return;
      if (isSignedPreviewStaleError(error)) {
        setStale(true);
        setSubmitError(SUBSCRIBE_SIGNED_COPY.staleHint);
        return;
      }
      setSubmitError(describeError(error));
    }
  };

  const canSubmit = canConfirmSubscribe(preview, nameError, submitting, gameDir, loading);
  const submitDisabledReason = submitting || loading ? undefined : gameDir === null ? SUBSCRIBE_SIGNED_COPY.noGameDir : nameError ?? undefined;
  const layoutKey = loading ? "loading" : preview !== null ? `preview:${preview.digest}:${submitError !== null}` : `error:${previewError !== null}`;

  const footer = (
    <div className={styles.footer}>
      {submitting ? (
        <Button variant="ghost" onClick={cancelActive}>
          {SUBSCRIBE_SIGNED_COPY.cancelTask}
        </Button>
      ) : (
        <Button variant="ghost" onClick={close}>
          {SUBSCRIBE_SIGNED_COPY.cancel}
        </Button>
      )}
      {stale && link !== null && (
        <Button variant="secondary" icon="refresh" disabled={loading} onClick={() => loadPreview(link)}>
          {SUBSCRIBE_SIGNED_COPY.reloadPreview}
        </Button>
      )}
      {previewError !== null && link !== null && (
        <Button variant="primary" icon="refresh" disabled={loading} onClick={() => loadPreview(link)}>
          {SUBSCRIBE_SIGNED_COPY.retryPreview}
        </Button>
      )}
      {preview !== null && !loading && (
        <Button
          variant="primary"
          icon="download"
          loading={submitting}
          disabled={!canSubmit && submitDisabledReason === undefined}
          disabledReason={submitDisabledReason}
          onClick={() => void confirm()}
        >
          {submitting ? SUBSCRIBE_SIGNED_COPY.subscribing : SUBSCRIBE_SIGNED_COPY.confirmSubscribe}
        </Button>
      )}
    </div>
  );

  return (
    <Modal
      open={open}
      onClose={close}
      title={SUBSCRIBE_SIGNED_COPY.title}
      icon="shield"
      size="lg"
      closeOnScrim={false}
      dismissible={!submitting}
      layoutKey={layoutKey}
      footer={footer}
    >
      {loading ? (
        <div className={styles.loadingBox}>
          <p className={styles.loadingLabel}>{SUBSCRIBE_SIGNED_COPY.loadingPreview}</p>
          <Skeleton shape="block" width="100%" height={72} radius="sm" />
          <Skeleton shape="block" width="100%" height={96} radius="sm" />
          <Skeleton shape="text" width="75%" />
        </div>
      ) : previewError !== null ? (
        <Callout tone="danger" fullText announce>
          <span className={styles.errorTitle}>{SUBSCRIBE_SIGNED_COPY.previewFailedTitle}</span>
          <span className={styles.errorBody}>{previewError}</span>
        </Callout>
      ) : preview !== null ? (
        <div className={styles.body}>
          <SignedPreviewBody preview={preview} />

          <section className={styles.section}>
            <Field label={SUBSCRIBE_SIGNED_COPY.instanceNameSection} hint={SUBSCRIBE_SIGNED_COPY.instanceNameHint} error={nameError ?? undefined} reserve>
              <TextInput
                id={nameFieldId}
                size="sm"
                value={selection.name}
                invalid={nameError !== null}
                disabled={submitting}
                onChange={(next) => setSelection((prev) => ({ ...prev, name: next }))}
                {...{ [AUTOFOCUS_ATTR]: "" }}
              />
            </Field>
          </section>

          {preview.groups.length > 0 && (
            <section className={styles.section}>
              <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.groupsSection}</h3>
              <div className={styles.checkList}>
                {preview.groups.map((group) => (
                  <div key={group.id} className={styles.checkRow}>
                    <Checkbox
                      checked={selection.groups.includes(group.id)}
                      disabled={submitting}
                      onChange={() => setSelection((prev) => ({ ...prev, groups: toggleGroup(prev.groups, group.id) }))}
                      label={
                        <span className={styles.checkLabel}>
                          <ThirdPartyText text={group.name} field="version_name" />
                          {group.summary !== null && group.summary.trim() !== "" && (
                            <span className={styles.authoredNote}>
                              <ThirdPartyText text={group.summary} field="version_name" />
                            </span>
                          )}
                        </span>
                      }
                    />
                    <span className={styles.checkMeta}>{SUBSCRIBE_SIGNED_COPY.groupMeta(group.files, group.bytes)}</span>
                  </div>
                ))}
              </div>
            </section>
          )}

          {preview.servers.length > 0 && (
            <section className={styles.section}>
              <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.serversSection}</h3>
              <p className={styles.authoredNote}>{SUBSCRIBE_SIGNED_COPY.serversHint}</p>
              <div className={styles.checkList}>
                {preview.servers.map((server, index) => (
                  <div key={`${index}:${server.address}`} className={styles.checkRow}>
                    <Checkbox
                      checked={selection.pinServers.includes(index)}
                      disabled={submitting}
                      onChange={() => setSelection((prev) => ({ ...prev, pinServers: toggleServer(prev.pinServers, index) }))}
                      label={
                        <span className={styles.checkLabel}>
                          <ThirdPartyText text={server.name} field="project_name" />
                          <span className={styles.monoMuted}>{server.address}</span>
                        </span>
                      }
                    />
                  </div>
                ))}
              </div>
            </section>
          )}

          <section className={styles.section}>
            <h3 className={styles.sectionTitle}>{SUBSCRIBE_SIGNED_COPY.modeSection}</h3>
            <RadioTile<SignedMode>
              value={selection.mode}
              onChange={(mode) => setSelection((prev) => ({ ...prev, mode }))}
              options={MODE_OPTIONS}
              columns={2}
              ariaLabel={SUBSCRIBE_SIGNED_COPY.modeSection}
              disabled={submitting}
            />
          </section>

          <Appear>
            {submitError !== null && (
              <Callout key="submit-error" tone="danger" fullText announce>
                <span className={styles.errorTitle}>{SUBSCRIBE_SIGNED_COPY.subscribeFailedTitle}</span>
                <span className={styles.errorBody}>{submitError}</span>
              </Callout>
            )}
          </Appear>
        </div>
      ) : null}
    </Modal>
  );
}
