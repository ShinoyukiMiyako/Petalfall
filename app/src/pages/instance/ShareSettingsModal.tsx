// 将游戏设置应用到其他实例：勾选要带的几部分与目标实例，一次写进去。头图菜单经 AnimatePresence 只在打开时挂载它，
// 每次打开都重新读来源有哪几部分、各个目标能不能带键位。来源此刻能不能应用由调用方经 lockReason 给出。
//
// 目标的游戏开着（或与它共用设置的不隔离实例开着）时不能勾：开着的游戏退出时会按内存里的状态重写设置，写进去的留不住。
// 已经勾上的目标之后开了游戏，勾选留着、行变成不可选，提交时只交还能写的那些。键位写法与来源不同的目标照样能勾，行上写明
// 不应用键位；只勾了键位时它们什么都写不进去，行不可选。来源的服务器列表读不了时只有这一项不可选，其余几项照常。
// 应用完弹通知，带「撤销」：逐个恢复这次写过的设置。

import { useState, type JSX } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { InstanceAvatar } from "../../launch/InstanceAvatar";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useGameSettingsPlan, type SettingsPart, type SettingsSharePlanDto, type SettingsTargetDto } from "../../state/queries/game-settings";
import { activeSession, findInstance, sharedWorkingDirGame } from "../../state/selectors";
import type { LauncherState } from "../../state/store";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Checkbox } from "../../ui/Checkbox";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { SectionTitle } from "../../ui/SectionTitle";
import { Skeleton } from "../../ui/Skeleton";
import { LOADER_NAME } from "../../copy/common";
import { LOCK_REASON } from "./copy";
import exportStyles from "./export.module.css";
import { workLock } from "./model";
import styles from "./move.module.css";
import shareStyles from "./share-settings.module.css";
import { SHARE_SETTINGS_COPY as COPY } from "./share-settings-copy";

const PARTS: readonly SettingsPart[] = ["keys", "video", "sound", "servers"];

export interface ShareSettingsModalProps {
  inst: InstanceSummary;
  /** 来源此刻不能应用的原因（与菜单项同一条）；能应用为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

/** 目标此刻不能写的原因：实例被任务占着、游戏开着、共用设置的不隔离实例开着；能写为 null。 */
function targetLock(state: Pick<LauncherState, "sessions" | "instances">, id: string): string | null {
  const inst = findInstance(state, id);
  if (inst === undefined) return null;
  const work = workLock(inst.status === "installing", inst.activity);
  if (work !== null) return LOCK_REASON.work.settings[work];
  if (activeSession(state, id) !== null) return COPY.targetRunning;
  const shared = sharedWorkingDirGame(state, inst);
  return shared === null ? null : COPY.targetShared(shared);
}

/** 来源没有这一部分可带时复选框上的原因：服务器列表分为空与无法读取两种。 */
function partMissing(part: SettingsPart, serversUnreadable: boolean): string {
  if (part !== "servers") return COPY.partMissing;
  return serversUnreadable ? COPY.serversUnreadable : COPY.serversMissing;
}

/** 带不了键位的目标行上写的原因。 */
function keysNote(keys: SettingsTargetDto["keys"]): string {
  return keys === "different" ? COPY.keysDifferent : COPY.keysUnknown;
}

/** 版本与加载器，与安装面板的目标行同一写法。 */
function instanceMeta(inst: InstanceSummary): string {
  return [inst.mcVersion === null ? "" : inst.mcVersion, LOADER_NAME[inst.loader]].filter((s) => s !== "").join(" · ");
}

export function ShareSettingsModal({ inst, lockReason, onClose }: ShareSettingsModalProps): JSX.Element {
  const run = useRunner();
  const actions = useLauncherActions();
  const plan = useGameSettingsPlan(inst.id);
  const gate = useLoadingGate(plan.status === "loading");
  const shown = gate.view === "content" && plan.status === "ready" ? plan.data : null;
  // 记没勾的部分：读到时默认来源有的全选上；目标默认一个都不勾
  const [offParts, setOffParts] = useState<ReadonlySet<SettingsPart>>(new Set());
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  // 写入期间按钮转圈、不再收点击：后端同一时刻只做一次应用或恢复，连点的第二下会报错
  const [submitting, setSubmitting] = useState(false);
  const targets = shown === null ? [] : shown.targets;
  const busy = useLauncherSelector((s) => targets.map((t) => targetLock(s, t.id)), shallowArrayEqual);
  const parts = shown === null ? [] : shown.parts.filter((part) => !offParts.has(part));
  // 只勾了键位时，带不了键位的目标什么都写不进去：行不可选，原因就是不应用键位的那一句
  const keysOnly = parts.length === 1 && parts[0] === "keys";
  const locks = targets.map((t, i) => (busy[i] !== null ? busy[i] : keysOnly && t.keys !== "same" ? keysNote(t.keys) : null));
  const chosen = targets.filter((t, i) => picked.has(t.id) && locks[i] === null).map((t) => t.id);
  // 不隔离的目标共用一份设置：选中其中一个，没选的那些也一并改到，底栏的个数要算上它们
  const sharing = useLauncherSelector((s) => targets.map((t) => findInstance(s, t.id)?.isolated === false), shallowArrayEqual);
  const sharedChosen = targets.some((t, i) => sharing[i] && chosen.includes(t.id));
  const overwritten = targets.filter((t, i) => chosen.includes(t.id) || (sharedChosen && sharing[i])).length;
  const reflow = useReflow<HTMLDivElement>();

  const submitReason =
    lockReason !== undefined
      ? lockReason
      : gate.view !== "content" || plan.status === "loading"
        ? COPY.checkingReason
        : plan.status === "error"
          ? COPY.previewFailedReason
          : parts.length === 0
            ? COPY.nonePartPicked
            : chosen.length === 0
              ? COPY.noneTargetPicked
              : undefined;
  // 来源没有设置、没有别的实例时没有可选的东西，正文已经写明，底栏不再写「请选择……」
  const selectable = shown !== null && shown.parts.length > 0 && targets.length > 0;

  const submit = async () => {
    setSubmitting(true);
    const outcome = await run(() => actions.applyGameSettings(inst.id, chosen, parts), COPY.applyError);
    if (!outcome.ok) {
      setSubmitting(false);
      return;
    }
    onClose();
    const { changed, backed_up: backedUp, unchanged } = outcome.value;
    if (changed.length === 0) {
      actions.toast("info", COPY.allUnchanged(inst.name));
      return;
    }
    const undo = {
      label: COPY.undo,
      errorTitle: COPY.undoError,
      run: async () => {
        await actions.restoreGameSettings(backedUp);
        actions.toast("success", COPY.undone);
      },
    };
    const title = changed.length === 1 ? COPY.appliedOne(inst.name, changed[0]) : COPY.appliedMany(inst.name, changed.length);
    actions.toast("success", title, unchanged.length === 0 ? undefined : COPY.unchangedBody(unchanged.length), { action: undo });
  };

  const footer = (
    <>
      {selectable && <span className={shareStyles.status}>{submitReason === undefined ? COPY.willOverwrite(overwritten) : submitReason}</span>}
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button variant="primary" icon="check" disabledReason={submitReason} loading={submitting} onClick={() => void submit()}>
        {COPY.confirm}
      </Button>
    </>
  );

  const layoutKey = `${gate.view}:${plan.status}:${shown === null ? "" : `${shown.parts.join(",")}:${targets.length}`}`;

  return (
    <Modal open onClose={onClose} closeOnScrim={false} title={COPY.title} icon="sliders" subtitle={COPY.subtitle(inst.name)} size="md" footer={footer} layoutKey={layoutKey}>
      <div ref={reflow} className={styles.body}>
        <Loadable view={gate.view} skeleton={<PlanSkeleton />} busyLabel={COPY.checking}>
          {() => {
            if (plan.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button variant="ghost" size="sm" onClick={plan.reload}>
                      {COPY.retry}
                    </Button>
                  }
                >
                  {COPY.previewError(errorText(plan.error))}
                </Callout>
              );
            }
            if (plan.status !== "ready") throw new Error("加载门已放行，游戏设置却还没有读到");
            return (
              <PlanDetails
                source={inst}
                plan={plan.data}
                offParts={offParts}
                onPart={(part, on) => {
                  const next = new Set(offParts);
                  if (on) next.delete(part);
                  else next.add(part);
                  setOffParts(next);
                }}
                picked={picked}
                locks={locks}
                onPick={(id, on) => {
                  const next = new Set(picked);
                  if (on) next.add(id);
                  else next.delete(id);
                  setPicked(next);
                }}
              />
            );
          }}
        </Loadable>
      </div>
    </Modal>
  );
}

/** 两节的标题照常写出，四部分的勾选与目标实例画成骨架。 */
function PlanSkeleton() {
  return (
    <div className={styles.body}>
      <div className={styles.block}>
        <SectionTitle level={3}>{COPY.partsTitle}</SectionTitle>
        <Skeleton shape="text" lines={4} />
      </div>
      <div className={styles.block}>
        <SectionTitle level={3}>{COPY.targetsTitle}</SectionTitle>
        <Skeleton shape="text" lines={2} />
      </div>
    </div>
  );
}

interface PlanDetailsProps {
  source: InstanceSummary;
  plan: SettingsSharePlanDto;
  offParts: ReadonlySet<SettingsPart>;
  onPart(part: SettingsPart, on: boolean): void;
  picked: ReadonlySet<string>;
  /** 与 plan.targets 一一对应的不能写的原因。 */
  locks: readonly (string | null)[];
  onPick(id: string, on: boolean): void;
}

function PlanDetails({ source, plan, offParts, onPart, picked, locks, onPick }: PlanDetailsProps) {
  const instances = useLauncherSelector((s) => plan.targets.map((t) => findInstance(s, t.id)), shallowArrayEqual);
  // 只有一份读不了的服务器列表时不算没有设置：照常列出几部分，让服务器列表那一项写明原因
  if (plan.parts.length === 0 && !plan.servers_unreadable) return <Callout tone="info">{COPY.emptySource}</Callout>;
  const keys = plan.parts.includes("keys") && !offParts.has("keys");
  const sharedTargets = instances.some((i) => i !== undefined && i.isolated === false);
  return (
    <div className={styles.body}>
      <section className={styles.block}>
        <SectionTitle level={3}>{COPY.partsTitle}</SectionTitle>
        <ul className={exportStyles.extras}>
          {PARTS.map((part) => {
            const present = plan.parts.includes(part);
            const disabledReason = present ? undefined : partMissing(part, plan.servers_unreadable);
            // 服务器列表读不了是来源文件出了问题，原因直接写在说明位上，不只藏在悬停提示里
            const unreadable = part === "servers" && plan.servers_unreadable;
            return (
              <li key={part} className={shareStyles.part}>
                <Checkbox checked={present && !offParts.has(part)} onChange={(on) => onPart(part, on)} label={COPY.part[part]} disabledReason={disabledReason} />
                {unreadable ? (
                  <span className={`${exportStyles.extraHint} ${shareStyles.reason}`} data-tone="warn">
                    {COPY.serversUnreadable}
                  </span>
                ) : (
                  <span className={exportStyles.extraHint} data-disabled={present ? undefined : ""}>
                    {COPY.partHint[part]}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      </section>
      <section className={styles.block}>
        <SectionTitle level={3}>{COPY.targetsTitle}</SectionTitle>
        {/* 覆盖前要知道的事写在列表之前：目标一多，列表之后的内容要滚动才看得到 */}
        {plan.targets.length > 0 && <p className={styles.hint}>{COPY.backupNote}</p>}
        <Appear>
          {source.isolated === false && (
            <p key="hidden" className={styles.hint}>
              {COPY.sharedHidden}
            </p>
          )}
          {source.isolated !== false && sharedTargets && (
            <p key="shared" className={styles.hint}>
              {COPY.sharedTargets}
            </p>
          )}
        </Appear>
        {plan.targets.length === 0 ? (
          <p className={styles.hint}>{COPY.noTargets}</p>
        ) : (
          <List variant="inset">
            {plan.targets.flatMap((target, i) => {
              const summary = instances[i];
              // 实例列表还没刷新到这个实例：等列表刷新后再列出，后端给的目标总在列表里
              if (summary === undefined) return [];
              return [<TargetRow key={target.id} target={target} inst={summary} keys={keys} lock={locks[i]} checked={picked.has(target.id)} onToggle={(on) => onPick(target.id, on)} />];
            })}
          </List>
        )}
      </section>
    </div>
  );
}

interface TargetRowProps {
  target: SettingsTargetDto;
  inst: InstanceSummary;
  /** 勾选了键位：写法不同的目标要在行上写明不应用键位。 */
  keys: boolean;
  lock: string | null;
  checked: boolean;
  onToggle(on: boolean): void;
}

/** 一个目标实例：复选框是唯一的交互控件；不能写的行淡化，原因写在元信息位；不带键位的照样能选，原因同样写在元信息位。 */
function TargetRow({ target, inst, keys, lock, checked, onToggle }: TargetRowProps) {
  const note = lock !== null ? lock : keys && target.keys !== "same" ? keysNote(target.keys) : null;
  return (
    <ListRow
      title={inst.name}
      meta={
        note === null ? (
          instanceMeta(inst)
        ) : (
          <span className={shareStyles.reason} data-tone={lock === null ? "warn" : undefined} title={note}>
            {note}
          </span>
        )
      }
      leading={
        <span className={shareStyles.lead}>
          <Checkbox checked={checked && lock === null} onChange={onToggle} disabled={lock !== null} ariaLabel={COPY.targetLabel(inst.name, note)} />
          <InstanceAvatar instance={inst} size={32} />
        </span>
      }
      selected={checked && lock === null}
      inactive={lock !== null}
    />
  );
}
