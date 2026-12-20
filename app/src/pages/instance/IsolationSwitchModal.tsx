// 切换版本隔离前的说明：实例要从共用的 .minecraft 换到自己的文件夹，而原位置有存档或游戏设置。写清两处位置，勾选要复制过去的
// 存档与游戏设置；「复制并切换」入队一个任务，复制完才写设置，「直接切换」只改设置。原位置的东西都不动。
// 经 AnimatePresence 只在打开时挂载，每次打开都重新读预览，勾选从默认值（全选）开始。

import { useState } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSettings, InstanceSummary } from "../../domain/adapt";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import { useIsolationMove, type IsolationMoveDto, type WorldDto } from "../../state/queries/instance";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Checkbox } from "../../ui/Checkbox";
import { Inset } from "../../ui/Inset";
import { KV } from "../../ui/KV";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { WorldPicker } from "../shared/world-picker/WorldPicker";
import { ISOLATION_SWITCH_COPY as COPY } from "./isolation-copy";
import { worldName } from "./model";
import exportStyles from "./export.module.css";
import styles from "./move.module.css";

export interface IsolationSwitchModalProps {
  inst: InstanceSummary;
  /** 要改成的隔离设置。 */
  isolation: InstanceSettings["isolation"];
  /** 此刻写不了实例设置的原因（两个按钮都看它）；能写为 undefined。 */
  settingsLock: string | undefined;
  /** 此刻动不了存档的原因（游戏开着、存档上有别的任务），只挡「复制并切换」；能动为 undefined。 */
  copyLock: string | undefined;
  /** 不复制、只改设置：与设置页其余各项同一条乐观保存。 */
  onSwitchOnly(): void;
  onClose(): void;
}

export function IsolationSwitchModal({ inst, isolation, settingsLock, copyLock, onSwitchOnly, onClose }: IsolationSwitchModalProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  const preview = useIsolationMove(inst.id, isolation);
  const gate = useLoadingGate(preview.status === "loading");
  // 记没勾的：读到时默认全选。游戏设置默认一起带上：换了位置后键位与服务器列表都是空的
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const [carry, setCarry] = useState(true);
  const reflow = useReflow<HTMLDivElement>();

  const moving = gate.view === "content" && preview.status === "ready" ? preview.data : null;
  const worlds = moving === null ? [] : moving.worlds;
  const picked = worlds.filter((w) => !excluded.has(w.dir_name));
  const carrySettings = carry && moving !== null && moving.settings_files.length > 0;

  const copyReason =
    gate.view !== "content" || preview.status === "loading"
      ? COPY.checkingReason
      : preview.status === "error"
        ? COPY.previewFailedReason
        : moving === null || (worlds.length === 0 && moving.settings_files.length === 0)
          ? COPY.emptyReason
          : picked.length === 0 && !carrySettings
            ? COPY.nonePicked
            : settingsLock !== undefined
              ? settingsLock
              : copyLock;

  const copyAndSwitch = async () => {
    const refs = picked.map((w) => ({ dir: w.dir_name, name: worldName(w) }));
    const outcome = await run(() => actions.switchIsolation(inst.id, isolation, refs, carrySettings), ACTION_ERROR.switchIsolation);
    if (outcome.ok) onClose();
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button
        variant="secondary"
        disabledReason={settingsLock}
        onClick={() => {
          onSwitchOnly();
          onClose();
        }}
      >
        {COPY.switchOnly}
      </Button>
      <Button variant="primary" icon="copy" disabledReason={copyReason} onClick={() => void copyAndSwitch()}>
        {COPY.copyAndSwitch}
      </Button>
    </>
  );

  const layoutKey = `${gate.view}:${preview.status}:${moving === null ? "" : `${worlds.length}:${moving.settings_files.length}`}`;

  return (
    <Modal open onClose={onClose} closeOnScrim={false} title={COPY.title} icon="layers" subtitle={inst.name} size="md" footer={footer} layoutKey={layoutKey}>
      <div ref={reflow} className={styles.body}>
        <p className={styles.hint}>{COPY.lead}</p>
        <Loadable view={gate.view} skeleton={<MoveSkeleton />} busyLabel={COPY.checking}>
          {() => {
            if (preview.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button variant="ghost" size="sm" onClick={preview.reload}>
                      {COPY.retry}
                    </Button>
                  }
                >
                  {COPY.previewError(errorText(preview.error))}
                </Callout>
              );
            }
            if (preview.status !== "ready") throw new Error("加载门已放行，切换隔离的预览却还没有结果");
            if (preview.data === null) return <p className={styles.hint}>{COPY.noMove}</p>;
            return (
              <MoveDetails
                moving={preview.data}
                picked={picked}
                onPick={(next) => setExcluded(new Set(worlds.filter((w) => !next.has(w.dir_name)).map((w) => w.dir_name)))}
                carry={carry}
                onCarry={setCarry}
              />
            );
          }}
        </Loadable>
      </div>
    </Modal>
  );
}

/** 两处位置的键照常写出、值画成骨架，下面一块按勾选列表的大致高度占位。 */
function MoveSkeleton() {
  return (
    <div className={styles.block}>
      <Inset>
        <KV rows={[COPY.from, COPY.to].map((label) => ({ label, value: <Skeleton shape="text" width={200} /> }))} />
      </Inset>
      <Skeleton shape="text" lines={3} />
    </div>
  );
}

interface MoveDetailsProps {
  moving: IsolationMoveDto;
  picked: readonly WorldDto[];
  onPick(next: ReadonlySet<string>): void;
  carry: boolean;
  onCarry(next: boolean): void;
}

function MoveDetails({ moving, picked, onPick, carry, onCarry }: MoveDetailsProps) {
  const { copyText } = useShell();
  const worlds = moving.worlds;
  const files = moving.settings_files;
  return (
    <div className={styles.block}>
      <Inset>
        <KV
          rows={[
            { label: COPY.from, value: moving.from_saves, copy: moving.from_saves },
            { label: COPY.to, value: moving.to_saves, copy: moving.to_saves },
          ]}
          onCopy={copyText}
          copyFeedbackMs={COPY_FEEDBACK_MS}
        />
      </Inset>
      {worlds.length > 0 && (
        <>
          <p className={styles.hint}>{COPY.pickHint}</p>
          <WorldPicker
            items={worlds.map((w) => ({ key: w.dir_name, name: worldName(w), sizeBytes: w.size_bytes, lastPlayed: w.last_played }))}
            picked={new Set(picked.map((w) => w.dir_name))}
            onChange={onPick}
          />
        </>
      )}
      {files.length > 0 && (
        <div className={exportStyles.disabledBlock}>
          <Checkbox checked={carry} onChange={onCarry} label={COPY.carrySettings} />
          <span className={exportStyles.extraHint}>{COPY.carrySettingsFiles(files)}</span>
        </div>
      )}
      {worlds.length === 0 && files.length === 0 && <p className={styles.hint}>{COPY.empty}</p>}
    </div>
  );
}
