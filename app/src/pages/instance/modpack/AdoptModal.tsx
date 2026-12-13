// 改用整合包的配置：从更新记录的底栏打开。列出更新时保留了现有内容、此刻仍可改用的配置，勾选的换成整合包当前版本里的
// 内容。只在开着时订阅可改用的配置与整合包状态；配置清单用打开更新记录时刚读到的那份（见
// useModpackAdoptableAsRead）。关上即清勾选，退场画的是关上那一刻的样子。
// 两份数据都有了结果才换上正文，一次到位。确认只是入队：清单在打开期间过时（配置被改回、整合包被更新）时，任务以
// modpack_sync_adopt_unavailable 失败，由任务失败的常规路径报出原文。

import { useState } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { useModpackAdoptableAsRead, useModpackSyncStatus } from "../../../state/queries/modpack";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Checkbox } from "../../../ui/Checkbox";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { Skeleton } from "../../../ui/Skeleton";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import { ModuleError, SlowHint } from "../parts";
import { MODPACK_ADOPT_COPY } from "./copy";
import styles from "./history.module.css";
import { adoptConfirmReason, versionLabel } from "./history-model";
import { adoptAllState, adoptLabel } from "./plan-model";
import type { AdoptModalProps } from "./types";

const COPY = MODPACK_ADOPT_COPY;

export function AdoptModal({ open, inst, queryId, packName, lock, onClose }: AdoptModalProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const id = open ? queryId : null;
  const adoptable = useModpackAdoptableAsRead(id);
  const status = useModpackSyncStatus(id);
  // 加载门放在渲染 Modal 的这一层：骨架换成正文时这一层重渲染，面板才接得住尺寸变化
  const gate = useLoadingGate(adoptable.status === "loading" || status.status === "loading");
  const failed = adoptable.status === "error" ? adoptable.error : status.status === "error" ? status.error : null;
  const view = gate.view !== "content" ? "loading" : failed !== null ? "error" : "ready";
  const files = view === "ready" && adoptable.status === "ready" ? adoptable.data : null;
  const current = status.status === "ready" ? status.data.current : null;

  const [checked, setChecked] = useState<ReadonlySet<string>>(() => new Set());
  if (!open && checked.size > 0) setChecked(new Set());
  const picked = files === null ? [] : files.filter((path) => checked.has(path));
  const reason = adoptConfirmReason({ lock, view, picked: picked.length });

  const toggle = (path: string) =>
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  const toggleAll = (adopt: boolean) => setChecked(!adopt || files === null ? new Set() : new Set(files));

  const confirm = () => {
    if (picked.length === 0) throw new Error("一个配置都没勾，确认键却可以点");
    void run(
      () => actions.adoptModpackFiles({ instanceId: inst.id, packName, version: current === null ? null : current.version_number, paths: picked }),
      ACTION_ERROR.adoptModpack,
    ).then((outcome) => {
      if (outcome.ok) onClose();
    });
  };

  const retry = () => {
    if (adoptable.status === "error") adoptable.reload();
    if (status.status === "error") status.reload();
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      size="md"
      icon="switch"
      title={COPY.title}
      layoutKey={`${view}|${files === null ? "none" : files.length}`}
      footer={
        <>
          <Button onClick={onClose}>{COPY.cancel}</Button>
          <Button variant="primary" icon="switch" disabledReason={reason} onClick={confirm}>
            {COPY.confirm}
          </Button>
        </>
      }
    >
      <div className={styles.stack}>
        <Loadable view={gate.view} skeleton={<AdoptSkeleton />} busyLabel={COPY.loading}>
          {() => {
            if (failed !== null) return <ModuleError title={COPY.loadFailed} error={failed} onRetry={retry} />;
            if (files === null) throw new Error("可改用的配置的加载门已放行，清单却还在读取");
            if (files.length === 0) return <p className={styles.lead}>{COPY.empty}</p>;
            return (
              <div className={styles.adopt}>
                <p className={styles.lead}>{COPY.body(versionLabel(current))}</p>
                <Checkbox checked={adoptAllState(files, checked)} onChange={toggleAll} label={COPY.all} />
                <ul className={styles.adoptList}>
                  {files.map((path) => (
                    <li key={path} className={styles.adoptRow}>
                      <Checkbox checked={checked.has(path)} onChange={() => toggle(path)} ariaLabel={adoptLabel(path)} />
                      <ThirdPartyText text={path} field="path" />
                    </li>
                  ))}
                </ul>
              </div>
            );
          }}
        </Loadable>
        <Appear>{gate.slow && <SlowHint key="slow" slow />}</Appear>
      </div>
    </Modal>
  );
}

function AdoptSkeleton() {
  return (
    <div className={styles.adopt}>
      <Skeleton shape="text" lines={2} />
      <Skeleton shape="text" lines={3} width="60%" />
    </div>
  );
}
