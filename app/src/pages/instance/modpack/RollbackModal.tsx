// 回到上一版的确认弹窗。不另设命令：来回两版与 backupId 取整合包状态，上一版在不在平台上看版本表，
// 回去后变旧的 Mod 数看更新记录（见 rollbackPreview）。只在开着时订阅这三份数据，关上后退场画的是关上那一刻的样子。
// 版本表与卡共用一份缓存，打开的一方每次先让它失效，这里等重取回来，不按卡上早先读到的那份判断。
// 三份都有了结果才换上正文：上一版在不在平台上决定正文里有没有那块提示，正文一次到位，不先画一半再长出一块。
// 上一版已不在版本列表中、或连不上平台确认不了，都要勾「仍然回到此版本」才能确认；勾了才让后端不再向平台核对。
// 勾选只对勾的那一份备份算数：打开期间回滚目标换了（别处清了备份又更新过）就要重勾。
// 确认只是入队：回滚任务的失败（备份已不是回滚目标、上一版看不见、上次的操作未完成）由任务失败的常规路径报出原文，
// 并让整合包状态与更新记录失效重读。

import { useState } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import type { Platform } from "../../../domain/types";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { rollbackPreview, useModpackHistory, useModpackSyncStatus, useModpackVersions, type RollbackPreview } from "../../../state/queries/modpack";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { Skeleton } from "../../../ui/Skeleton";
import { ModuleError, SlowHint } from "../parts";
import { MODPACK_CARD_COPY, MODPACK_HISTORY_COPY, MODPACK_ROLLBACK_COPY } from "./copy";
import styles from "./history.module.css";
import { rollbackConfirmReason, rollbackNeedsAck, versionLabel } from "./history-model";
import type { RollbackModalProps } from "./types";

const COPY = MODPACK_ROLLBACK_COPY;

export function RollbackModal({ open, inst, queryId, lock, onClose }: RollbackModalProps) {
  const platform = inst.modpack === null ? null : inst.modpack.platform;
  if (platform === null) throw new Error(`实例 ${inst.id} 不是平台整合包，不该挂回到上一版的确认弹窗`);
  const actions = useLauncherActions();
  const run = useRunner();
  const id = open ? queryId : null;
  const status = useModpackSyncStatus(id);
  const versions = useModpackVersions(id);
  const history = useModpackHistory(id);
  // 加载门放在渲染 Modal 的这一层：骨架换成正文时这一层重渲染，面板才接得住尺寸变化。版本表在重取（打开前由区块失效，
  // 见 ModpackSection）时手里还是旧的那份，上一版在不在平台上要等新的回来才算数
  const gate = useLoadingGate(status.status === "loading" || versions.status === "loading" || versions.refreshing || history.status === "loading");
  // 版本表读不出不算失败：那是「无法确认上一版是否仍在平台上」
  const failed = status.status === "error" ? status.error : history.status === "error" ? history.error : null;
  const view = gate.view !== "content" ? "loading" : failed !== null ? "error" : "ready";
  const preview = view === "ready" && status.status === "ready" && history.status === "ready" ? rollbackPreview(status.data, versions, history.data) : null;
  const pending = status.status === "ready" && status.data.pending !== null;

  // 勾选记在那一份备份上；关上即清，下次打开从没勾开始
  const [ackedFor, setAckedFor] = useState<string | null>(null);
  if (!open && ackedFor !== null) setAckedFor(null);
  const acked = preview !== null && ackedFor === preview.backupId;
  const needsAck = preview !== null && rollbackNeedsAck(preview.listing);
  const reason = rollbackConfirmReason({ lock, view, pending, preview, acked });

  const confirm = () => {
    if (preview === null) throw new Error("回到上一版的预览还没读到，确认键却可以点");
    const modpack = inst.modpack;
    if (modpack === null) throw new Error(`实例 ${inst.id} 没有整合包记录，不该打开回到上一版`);
    void run(
      () =>
        actions.rollbackModpack({
          instanceId: inst.id,
          packName: modpack.name,
          fromVersion: preview.from === null ? null : preview.from.version_number,
          toVersion: preview.to.version_number,
          backupId: preview.backupId,
          allowUnlisted: needsAck && acked,
        }),
      ACTION_ERROR.rollback,
    ).then((outcome) => {
      if (outcome.ok) onClose();
    });
  };

  const retry = () => {
    if (status.status === "error") status.reload();
    if (history.status === "error") history.reload();
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      size="sm"
      title={COPY.title}
      layoutKey={`${view}|${preview === null ? "none" : `${preview.listing}|${preview.olderMods === null ? 0 : preview.olderMods}`}`}
      footer={
        <>
          <Button onClick={onClose}>{COPY.cancel}</Button>
          <Button variant="primary" icon="rollback" disabledReason={reason} onClick={confirm}>
            {COPY.confirm}
          </Button>
        </>
      }
    >
      <div className={styles.stack}>
        <Loadable view={gate.view} skeleton={<RollbackSkeleton />} busyLabel={COPY.loading}>
          {() => {
            if (failed !== null) return <ModuleError title={COPY.loadFailed} error={failed} onRetry={retry} />;
            if (preview === null) return <p className={styles.lead}>{MODPACK_CARD_COPY.backupsNone}</p>;
            return <RollbackBody preview={preview} platform={platform} acked={acked} onAck={(next) => setAckedFor(next ? preview.backupId : null)} onRetryVersions={versions.reload} />;
          }}
        </Loadable>
        <Appear>{gate.slow && <SlowHint key="slow" slow />}</Appear>
      </div>
    </Modal>
  );
}

function RollbackSkeleton() {
  return (
    <p className={styles.lead}>
      <Skeleton shape="text" lines={2} />
    </p>
  );
}

function RollbackBody({
  preview,
  platform,
  acked,
  onAck,
  onRetryVersions,
}: {
  preview: RollbackPreview;
  platform: Platform;
  acked: boolean;
  onAck(next: boolean): void;
  onRetryVersions(): void;
}) {
  const older = preview.olderMods !== null && preview.olderMods > 0 ? preview.olderMods : null;
  return (
    <div className={styles.rollback}>
      <p className={styles.lead}>{COPY.body(versionLabel(preview.from), versionLabel(preview.to))}</p>
      {older !== null && <p className={styles.lead}>{COPY.modsOlder(older)}</p>}
      {preview.listing === "unlisted" && (
        <Callout tone="danger" fullText>
          <span className={styles.calloutTitle}>{COPY.takenDownTitle(platform)}</span>
          <span>{COPY.takenDownBody}</span>
        </Callout>
      )}
      {preview.listing === "unknown" && (
        <Callout
          tone="warn"
          fullText
          action={
            <Button variant="ghost" size="sm" onClick={onRetryVersions}>
              {MODPACK_HISTORY_COPY.retry}
            </Button>
          }
        >
          {COPY.unknownListing(platform)}
        </Callout>
      )}
      {rollbackNeedsAck(preview.listing) && <Checkbox checked={acked} onChange={onAck} label={COPY.takenDownAck} />}
    </div>
  );
}
