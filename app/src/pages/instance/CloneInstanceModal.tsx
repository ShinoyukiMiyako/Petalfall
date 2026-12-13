// 复制实例：填新实例名 -> 预检 -> 确认后入队复制任务。头图菜单经 AnimatePresence 只在打开时挂载它，每次打开都重新预检。
// 实例此刻能不能复制（实例上的活动）由调用方经 lockReason 给出，打开期间被锁时主按钮据此禁用、填好的名字保留。
//
// 名字逐字输入时这一层每次都重渲染：弹窗面板只在预检的结论变了时才量尺寸、形变（layoutKey），预检的加载门也放在这一层。

import { useState, type JSX } from "react";
import { ACTION_ERROR, cloneBlockerReason } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { defaultInstanceName, instanceNameError, instanceNameNote } from "../../domain/rules";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useClonePreview, type ClonePreviewDto } from "../../state/queries/clone-upgrade";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Field } from "../../ui/Field";
import { Inset } from "../../ui/Inset";
import { KV, type KVRow } from "../../ui/KV";
import { Loadable } from "../../ui/Loadable";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { TextInput } from "../../ui/TextInput";
import { WarnNote } from "../../ui/WarnNote";
import { CLONE_COPY } from "./clone-copy";
import styles from "./move.module.css";

export interface CloneInstanceModalProps {
  inst: InstanceSummary;
  /** 实例此刻不能复制的原因（与菜单项同一条）；能复制为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

/** 新实例的默认名：「<原名> 副本」，与现有实例重名时按序号顺延。升级弹窗「在副本上升级」的副本名也用它。 */
export function defaultCloneName(name: string, existingIds: readonly string[]): string {
  return defaultInstanceName(CLONE_COPY.defaultName(name), existingIds, name);
}

/**
 * 主按钮此刻为什么不能点；能点为 undefined。依次看实例此刻的锁、新名字、预检：没回来、失败都不能复制，
 * 有拦截项时取第一条的原因（各条在弹窗里逐条列出）。
 */
export function cloneSubmitReason(lockReason: string | undefined, nameError: string | null, preview: { status: "loading" | "ready" | "error"; data?: ClonePreviewDto }): string | undefined {
  if (lockReason !== undefined) return lockReason;
  if (nameError !== null) return nameError;
  if (preview.status === "loading") return CLONE_COPY.checkingReason;
  if (preview.status === "error" || preview.data === undefined) return CLONE_COPY.previewFailedReason;
  return preview.data.blockers.length > 0 ? cloneBlockerReason(preview.data.blockers[0]) : undefined;
}

export function CloneInstanceModal({ inst, lockReason, onClose }: CloneInstanceModalProps): JSX.Element {
  const run = useRunner();
  const actions = useLauncherActions();
  const instances = useLauncherSelector((s) => s.instances);
  const ids = instances.map((i) => i.id);
  const [name, setName] = useState(() => defaultCloneName(inst.name, ids));
  // 校验与提交用同一个去掉首尾空格的名字
  const trimmed = name.trim();
  const nameError = instanceNameError(trimmed, ids, null, inst.nameOnJavaPath);
  const nameNote = instanceNameNote(trimmed, inst.nameOnJavaPath);
  const preview = useClonePreview(inst.id);
  const gate = useLoadingGate(preview.status === "loading");
  // 能确认的只有已经摆出来的那份结果：加载门还亮着加载态时（含骨架至少停留的那段）不算回来
  const submitReason = cloneSubmitReason(lockReason, nameError, gate.view === "content" ? preview : { status: "loading" });

  // 预检结果摆出来、提示行与拦截项增减时，排在后面的固定说明从原位置滑过去
  const bodyReflow = useReflow<HTMLDivElement>();

  const submit = async () => {
    const outcome = await run(() => actions.cloneInstance(inst.id, trimmed), ACTION_ERROR.cloneInstance);
    if (outcome.ok) onClose();
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {CLONE_COPY.cancel}
      </Button>
      <Button variant="primary" icon="copy" disabledReason={submitReason} onClick={() => void submit()}>
        {CLONE_COPY.confirm}
      </Button>
    </>
  );

  const shown = preview.status === "ready" ? preview.data : null;
  const layoutKey = `${gate.view}:${preview.status}:${shown === null ? "" : `${shown.isolated}:${shown.blockers.map((b) => b.kind).join(",")}`}`;

  return (
    <Modal open onClose={onClose} closeOnScrim={false} title={CLONE_COPY.title} icon="copy" subtitle={CLONE_COPY.subtitle(inst.name)} size="md" footer={footer} layoutKey={layoutKey}>
      <div ref={bodyReflow} className={styles.body}>
        <Field label={CLONE_COPY.nameLabel} hint={nameNote} error={nameError === null ? undefined : nameError} reserve>
          <TextInput
            size="md"
            value={name}
            onChange={setName}
            onEnter={() => {
              if (submitReason === undefined) void submit();
            }}
            {...{ [AUTOFOCUS_ATTR]: "" }}
          />
        </Field>
        <section className={styles.block}>
          <Loadable view={gate.view} skeleton={<PreviewSkeleton />} busyLabel={CLONE_COPY.checking}>
            {() => {
              if (preview.status === "error") {
                return (
                  <Callout
                    tone="danger"
                    announce
                    action={
                      <Button variant="ghost" size="sm" onClick={preview.reload}>
                        {CLONE_COPY.retry}
                      </Button>
                    }
                  >
                    {CLONE_COPY.previewError(errorText(preview.error))}
                  </Callout>
                );
              }
              if (preview.status !== "ready") throw new Error("加载门已放行，复制预检却还没有结果");
              return <ClonePreview preview={preview.data} />;
            }}
          </Loadable>
        </section>
        <p className={styles.hint}>{CLONE_COPY.excluded}</p>
      </div>
    </Modal>
  );
}

/** 每份预检都有的两行，键照常写出、值画成骨架，与回来的结果同一个排布。 */
function PreviewSkeleton() {
  return (
    <div className={styles.preview}>
      <Inset>
        <KV rows={[CLONE_COPY.size, CLONE_COPY.free].map((label) => ({ label, value: <Skeleton shape="text" width={96} /> }))} />
      </Inset>
    </div>
  );
}

function summaryRows(preview: ClonePreviewDto): KVRow[] {
  return [
    { label: CLONE_COPY.size, value: CLONE_COPY.sizeValue(preview.bytes, preview.files) },
    { label: CLONE_COPY.free, value: formatBytes(preview.available_bytes) },
  ];
}

function ClonePreview({ preview }: { preview: ClonePreviewDto }) {
  // 弹窗开着时实例有变动会重新预检：提示行与拦截项随之增减，排在后面的从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  const blocked = preview.blockers.length > 0;
  return (
    <div ref={reflow} className={styles.preview}>
      {/* 与原实例共用 Mod 与存档是确认前必须看到的：排在摘要之前，矮窗口里主体不滚动也露得出来 */}
      <Appear>{!preview.isolated && <WarnNote key="isolated">{CLONE_COPY.notIsolated}</WarnNote>}</Appear>
      <Inset>
        <KV rows={summaryRows(preview)} />
      </Inset>
      <Appear>
        {blocked && (
          <Callout key="blocked" tone="danger" announce>
            {CLONE_COPY.blockedTitle}
          </Callout>
        )}
        {blocked && (
          <ul key="blockers" className={styles.blockers} aria-label={CLONE_COPY.blockedTitle}>
            {preview.blockers.map((blocker) => (
              <li key={blocker.kind}>
                <WarnNote>
                  {cloneBlockerReason(blocker)}
                  {blocker.kind === "links" && <p className={styles.hint}>{CLONE_COPY.linkPaths(blocker.paths)}</p>}
                </WarnNote>
              </li>
            ))}
          </ul>
        )}
      </Appear>
    </div>
  );
}
