// 实例页整合包卡上的跟随控件：跟随级别切换（含「自动」走确认页）、24 小时延迟开关、
// 暂停时的恢复按钮（「提示」级别直接恢复跟随，「自动」级别走确认页），以及响应外部请求自动弹出确认页（useAutoFollowRequest）。

import { useEffect, useState } from "react";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import type { Platform } from "../../../domain/types";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { clearAutoFollowRequest, useAutoFollowRequest } from "../../../state/pack-gate";
import type { FollowLevel, PauseReason } from "../../../state/queries/modpack";
import { setAutoFollowDelay } from "../../../state/queries/pack-follow";
import { Button } from "../../../ui/Button";
import { Select, type SelectOption } from "../../../ui/Select";
import { Toggle } from "../../../ui/Toggle";
import { Tooltip } from "../../../ui/Tooltip";
import { MODPACK_CARD_COPY } from "../modpack/copy";
import { AutoFollowDialog } from "./AutoFollowDialog";
import styles from "./follow.module.css";

export interface FollowControlsProps {
  instanceId: string;
  level: FollowLevel;
  paused: PauseReason | null;
  /** 卡上另有提示条写明当前版本已撤下：因撤下而暂停时不再重复原因。 */
  delistedNoted?: boolean;
  /** 整合包来源平台，用于下架暂停原因文案；未传时默认 Modrinth。 */
  platform?: Platform;
  /** 「新版本发布满 24 小时再自动应用」开关的当前值，未提供时默认关闭。 */
  delay24h?: boolean;
  /** 实例当前不可改设置时的禁用原因（来自 ops.settingsReason）。 */
  lock?: string;
}

const FOLLOW_OPTIONS: readonly SelectOption<FollowLevel>[] = [
  { value: "none", label: MODPACK_CARD_COPY.follow.none, hint: MODPACK_CARD_COPY.followHint.none },
  { value: "prompt", label: MODPACK_CARD_COPY.follow.prompt, hint: MODPACK_CARD_COPY.followHint.prompt },
  { value: "auto", label: MODPACK_CARD_COPY.follow.auto, hint: AUTO_FOLLOW_COPY.followAutoHint },
];

export function FollowControls({ instanceId, level, paused, delistedNoted = false, platform = "modrinth", delay24h, lock }: FollowControlsProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const requested = useAutoFollowRequest(instanceId);
  const [dialogOpen, setDialogOpen] = useState(false);
  // 离开「自动」或切换「不跟随 / 提示」时先显示新值，待状态重读一致后交回；失败则退回
  const [chosen, setChosen] = useState<Exclude<FollowLevel, "auto"> | null>(null);
  if (chosen !== null && chosen === level) setChosen(null);

  const [syncedDelay, setSyncedDelay] = useState<boolean>(delay24h ?? false);
  const [prevDelaySync, setPrevDelaySync] = useState<{ id: string; delay: boolean | undefined }>({ id: instanceId, delay: delay24h });
  if (prevDelaySync.id !== instanceId || prevDelaySync.delay !== delay24h) {
    setPrevDelaySync({ id: instanceId, delay: delay24h });
    if (delay24h !== undefined) setSyncedDelay(delay24h);
    else if (prevDelaySync.id !== instanceId) setSyncedDelay(false);
  }

  useEffect(() => {
    if (!requested) return;
    clearAutoFollowRequest(instanceId);
    setDialogOpen(true);
  }, [requested, instanceId]);

  const effectiveLevel: FollowLevel = chosen === null ? level : chosen;

  const changeLevel = (next: FollowLevel) => {
    if (next === "auto") {
      setDialogOpen(true);
      return;
    }
    setChosen(next);
    void run(() => actions.setModpackFollow(instanceId, next), MODPACK_CARD_COPY.actionError.follow).then((outcome) => {
      if (!outcome.ok) setChosen(null);
    });
  };

  // 后端设为「提示」时一并解除暂停；成功不另行通知，状态重读后暂停行自然消失
  const resumeFollow = () => {
    void run(() => actions.setModpackFollow(instanceId, "prompt"), MODPACK_CARD_COPY.actionError.resumeFollow);
  };

  const toggleDelay = (next: boolean) => {
    const previous = syncedDelay;
    setSyncedDelay(next);
    void run(() => setAutoFollowDelay(instanceId, next), AUTO_FOLLOW_COPY.delaySaveFailed).then((outcome) => {
      if (!outcome.ok) setSyncedDelay(previous);
    });
  };

  return (
    <div className={styles.controls}>
      <div className={styles.controlRow}>
        <span className={styles.controlLabel}>{MODPACK_CARD_COPY.kvFollow}</span>
        <div className={styles.controlValue}>
          <Tooltip content={lock} wrap disabled={lock === undefined}>
            <span className={styles.locked} tabIndex={lock === undefined ? undefined : 0}>
              <Select
                size="sm"
                value={effectiveLevel}
                onChange={changeLevel}
                options={FOLLOW_OPTIONS}
                ariaLabel={MODPACK_CARD_COPY.followLabel}
                disabled={lock !== undefined}
              />
            </span>
          </Tooltip>
        </div>
      </div>

      {/* 不跟随时本来就不更新，说「已暂停」多余，也没有可恢复的；记录留在后端，改选别的级别时照旧处理 */}
      {paused !== null && effectiveLevel !== "none" && (
        <div className={styles.controlRow} data-follow-paused={paused}>
          <span className={styles.controlLabel}>{MODPACK_CARD_COPY.pausedTitle}</span>
          <div className={styles.controlValue}>
            {paused !== "delisted" ? (
              <span>{MODPACK_CARD_COPY.pausedReason[paused]}</span>
            ) : (
              !delistedNoted && <span>{PACK_SOURCE_COPY.pausedDelisted(platform)}</span>
            )}
            {effectiveLevel === "prompt" && (
              <Button variant="ghost" size="sm" icon="refresh" disabledReason={lock} onClick={resumeFollow}>
                {MODPACK_CARD_COPY.resumeFollow}
              </Button>
            )}
            {effectiveLevel === "auto" && (
              <Button variant="ghost" size="sm" icon="refresh" disabledReason={lock} onClick={() => setDialogOpen(true)}>
                {AUTO_FOLLOW_COPY.resumeAuto}
              </Button>
            )}
          </div>
        </div>
      )}

      {effectiveLevel === "auto" && (
        <div className={styles.delayRow}>
          <Toggle
            checked={syncedDelay}
            onChange={toggleDelay}
            label={AUTO_FOLLOW_COPY.delay24hToggle}
            description={AUTO_FOLLOW_COPY.delay24hHint}
            disabledReason={lock}
          />
        </div>
      )}

      <AutoFollowDialog
        open={dialogOpen}
        instanceId={instanceId}
        initialDelay24h={syncedDelay}
        lock={lock}
        onClose={() => setDialogOpen(false)}
        onEnabled={(confirmedDelay) => setSyncedDelay(confirmedDelay)}
      />
    </div>
  );
}
