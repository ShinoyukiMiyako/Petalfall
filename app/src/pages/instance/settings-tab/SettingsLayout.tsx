import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import type { InstanceSettings, InstanceSummary } from "../../../domain/adapt";
import { useLoadingGate } from "../../../lib/loading-gate";
import { REFLOW_PAUSED_ATTR, useReflow } from "../../../lib/reflow";
import { cx } from "../../../lib/util";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useInstanceSettings, useLaunchHooks } from "../../../state/queries/instance";
import type { ResourceResult } from "../../../state/resource";
import { isolationSwitching } from "../../../state/selectors";
import { SettingRow } from "../../../ui/SettingRow";
import { Skeleton } from "../../../ui/Skeleton";
import { useJavaInfo, useMemoryInfo } from "../hooks";
import styles from "../instance.module.css";
import { JVM_PRESET_KEYS, RESOLUTION_PRESETS } from "../model";
import type { InstanceOps } from "../ops";

export interface SettingsTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
}

export interface SettingsEditor {
  /** 磁盘上的值叠加还没回来的乐观补丁。 */
  value: InstanceSettings;
  /** 此刻写不了实例设置的原因（安装、补全、改名、删除、移到别的游戏目录进行中）；能写为 undefined。锁住时各控件不触发 save。 */
  locked: string | undefined;
  save(patch: Partial<InstanceSettings>): Promise<boolean>;
}

type SettingsKey = keyof InstanceSettings;

/** 乐观补丁里去掉 keys 中已经没有保存在路上的项（不给 keys 时看全部），什么都没去掉时原样返回。 */
function dropSettled(
  patch: Partial<InstanceSettings>,
  inFlight: ReadonlyMap<SettingsKey, number>,
  keys: readonly string[] = Object.keys(patch),
): Partial<InstanceSettings> {
  const settled = new Set(keys.filter((key) => !inFlight.has(key as SettingsKey)));
  if (!Object.keys(patch).some((key) => settled.has(key))) return patch;
  return Object.fromEntries(Object.entries(patch).filter(([key]) => !settled.has(key))) as Partial<InstanceSettings>;
}

function useSettingsEditor(id: string, settings: ResourceResult<InstanceSettings>, locked: string | undefined): SettingsEditor | null {
  const actions = useLauncherActions();
  const run = useRunner();
  const [patch, setPatch] = useState<Partial<InstanceSettings>>({});
  // 每一项还在路上的保存次数，没有保存在路上的项不在表里
  const inFlight = useRef(new Map<SettingsKey, number>());
  const data = settings.status === "ready" ? settings.data : null;
  // 重新读到磁盘上的值就以它为准，还有保存在路上的项除外：连着改同一项时，前一次保存落定后的重读先到，
  // 带回的是那一次的值，拿它盖掉乐观值，控件就先跳回前一次的选择、等后一次的重读回来再跳过去
  useEffect(() => setPatch((p) => dropSettled(p, inFlight.current)), [data]);
  if (data === null) return null;
  return {
    value: { ...data, ...patch },
    locked,
    save: async (next) => {
      const keys = Object.keys(next) as SettingsKey[];
      for (const key of keys) {
        const count = inFlight.current.get(key);
        inFlight.current.set(key, count === undefined ? 1 : count + 1);
      }
      setPatch((p) => ({ ...p, ...next }));
      let ok: boolean;
      try {
        ok = (await run(() => actions.updateInstanceSettings(id, next), ACTION_ERROR.instanceSettings)).ok;
      } finally {
        for (const key of keys) {
          const count = inFlight.current.get(key);
          if (count === undefined) throw new Error(`实例设置的 ${key} 没有登记在路上的保存，却有一次保存落定`);
          if (count === 1) inFlight.current.delete(key);
          else inFlight.current.set(key, count - 1);
        }
      }
      // 失败的这几项回到磁盘上的值；同一项后面还有保存在路上的，控件显示的已是那一次的值，留给它自己落定
      if (!ok) setPatch((p) => dropSettled(p, inFlight.current, keys));
      return ok;
    },
  };
}

export function useSettingsLayout(inst: InstanceSummary, queryId: string | null, ops: InstanceOps) {
  const settings = useInstanceSettings(queryId);
  const editor = useSettingsEditor(inst.id, settings, ops.settingsReason);
  const switching = useLauncherSelector((s) => isolationSwitching(s, inst.id));
  const java = useJavaInfo(inst, settings);
  const memory = useMemoryInfo(inst, settings, queryId);
  const hooks = useLaunchHooks(queryId);
  // 整页一个加载门：300 ms 内都读到就不出骨架；骨架出现后至少停留 300 ms，几张卡一起换成内容。
  // 等待期间各卡照样画同尺寸的骨架、只是看不见：数据到了原位交叉淡入，不先塌成卡头、再一齐撑开把下面推走
  const gate = useLoadingGate(editor === null || java.status === "loading" || memory.status === "loading" || hooks.status === "loading");
  const { stack, grid, left, right, press } = useSettingsGrid();
  return { settings, editor, switching, java, memory, hooks, gate, stack, grid, left, right, press };
}

/**
 * 按住参数框之后哪些窗口事件算松手。松手在哪儿都算，所以在窗口上收；按着时窗口失焦（切到别的窗口、系统弹窗抢走焦点），
 * 抬起事件不会再送到这里，失焦也算松手，免得网格的让位一直停到下一次在别处抬起指针。
 */
const PRESS_RELEASE_EVENTS = ["pointerup", "pointercancel", "blur"] as const;

/** 挂让位的容器，节点另记一份：按住参数框时直接在它上面开关暂停属性。 */
function usePausableReflow() {
  const reflow = useReflow<HTMLDivElement>();
  const node = useRef<HTMLDivElement | null>(null);
  const attach = useCallback(
    (el: HTMLDivElement | null) => {
      if (el === null) return;
      node.current = el;
      const stop = reflow(el);
      if (typeof stop !== "function") throw new Error("让位挂上节点时必定交回清理函数");
      return () => {
        node.current = null;
        stop();
      };
    },
    [reflow],
  );
  return { attach, node };
}

function useSettingsGrid() {
  // 横幅出入、某张卡变高变矮（数据到达、切换模式、提示出没）时，下面的内容从旧位置滑过去。
  // 两列各自排布：同列的卡片由列容器让位，通栏的卡片与紧凑档排在下面的那一列由网格让位
  const stack = useReflow<HTMLDivElement>();
  const { attach: grid, node: gridNode } = usePausableReflow();
  const { attach: left, node: leftNode } = usePausableReflow();
  const right = useReflow<HTMLDivElement>();
  // 按住 JVM 参数框（拖它的尺寸手柄）期间，它所在的左列与网格的让位都暂停：下面的卡片要跟着指针走，不能沿弹簧在后面追。
  // 暂停属性直接打在节点上、不经 React 状态：按下、松手不必让整页连同各张卡都重渲染一次，让位的观察者照样认得属性的增删。
  // 按着的期间框内点选文字不改尺寸，暂停也无妨
  const release = useRef<(() => void) | null>(null);
  const press = useCallback(() => {
    if (gridNode.current === null || leftNode.current === null) throw new Error("设置网格尚未挂载");
    const paused = [gridNode.current, leftNode.current];
    // 上一次按下还没等到松手（多指按下）：先收掉，窗口上的监听不叠加
    if (release.current !== null) release.current();
    const done = () => {
      for (const el of paused) el.removeAttribute(REFLOW_PAUSED_ATTR);
      for (const type of PRESS_RELEASE_EVENTS) window.removeEventListener(type, done);
      release.current = null;
    };
    for (const el of paused) el.setAttribute(REFLOW_PAUSED_ATTR, "");
    for (const type of PRESS_RELEASE_EVENTS) window.addEventListener(type, done);
    release.current = done;
  }, [gridNode, leftNode]);
  // 按着时离开设置页：摘掉窗口上的监听
  useEffect(
    () => () => {
      if (release.current !== null) release.current();
    },
    [],
  );
  return { stack, grid, left, right, press };
}

// ---------------------------------------------------------------- 骨架
// 骨架照真实内容的结构画：设置行用真实的 SettingRow 套骨架，行距、分隔线、内边距与内容一致；
// 控件按真实控件的高占位。条数与折行由数据决定的地方取典型值，剩下的高度差由网格的让位接住。

/** 小号控件（分段、按钮、输入框）的高。 */
export const SMALL_CONTROL_HEIGHT = 30;
/** 中号控件（撑满的分段、下拉）的高。 */
const CONTROL_HEIGHT = 36;
/** 开关的外框。 */
const TOGGLE_SKELETON = { width: 40, height: 24 } as const;
/** JVM 参数框的最小高：三行等宽字装得下，取它的下限。 */
const JVM_TEXTAREA_HEIGHT = 84;
/** Java 状态说明块：上下内边距、描边加两行字（标题一行、说明一行，最多两行）。 */
const JAVA_STATE_HEIGHT = 62;
/** 骨架里设置行标题的宽：四个字。 */
const TITLE_SKELETON_WIDTH = 64;

/** 一条设置行的骨架：标题一行、说明若干行，右侧是给定的控件占位。 */
function RowSkeleton({ lines, description, children }: { lines?: number; description?: ReactNode; children: ReactNode }) {
  return (
    <SettingRow title={<Skeleton shape="text" width={TITLE_SKELETON_WIDTH} />} description={description === undefined ? <Skeleton shape="text" lines={lines} /> : description}>
      {children}
    </SettingRow>
  );
}

export function MemorySkeleton() {
  return (
    <div className={styles.cardBody}>
      <Skeleton shape="block" width="100%" height={CONTROL_HEIGHT} radius="sm" />
      {/* 「跟随全局」框：真实的外框与行高，只把底色去掉，骨架条才看得见 */}
      <div className={cx(styles.followBox, styles.followSkeleton)}>
        <div className={styles.followText}>
          <span className={styles.followValue}>
            <Skeleton shape="text" width={96} />
          </span>
          <Skeleton shape="text" width="70%" />
        </div>
        <Skeleton shape="block" width={88} height={SMALL_CONTROL_HEIGHT} radius="sm" />
      </div>
    </div>
  );
}

export function JavaSkeleton() {
  return (
    <div className={styles.cardBody}>
      <Skeleton shape="block" width="100%" height={CONTROL_HEIGHT} radius="sm" />
      <Skeleton shape="block" width="100%" height={JAVA_STATE_HEIGHT} radius="md" />
    </div>
  );
}

export function JvmSkeleton() {
  return (
    <div className={styles.cardBody}>
      <Skeleton shape="block" width="100%" height={JVM_TEXTAREA_HEIGHT} radius="sm" />
      <div className={styles.chips}>
        {JVM_PRESET_KEYS.map((key) => (
          <Skeleton key={key} shape="block" width={88} height={SMALL_CONTROL_HEIGHT} radius="sm" />
        ))}
      </div>
      <div className={styles.actionsRow}>
        <span className={styles.hint}>
          <Skeleton shape="text" width={96} />
        </span>
        <Skeleton shape="block" width={56} height={SMALL_CONTROL_HEIGHT} radius="sm" />
        <Skeleton shape="block" width={96} height={SMALL_CONTROL_HEIGHT} radius="sm" />
      </div>
    </div>
  );
}

export function WindowSkeleton() {
  return (
    <div>
      <RowSkeleton lines={2}>
        <Skeleton shape="block" width={150} height={SMALL_CONTROL_HEIGHT} radius="sm" />
      </RowSkeleton>
      <RowSkeleton
        description={
          <span className={styles.resolutionNote}>
            <Skeleton shape="text" />
            <span className={styles.chips}>
              {RESOLUTION_PRESETS.map((p) => (
                <Skeleton key={`${p.width}x${p.height}`} shape="block" width={88} height={SMALL_CONTROL_HEIGHT} radius="sm" />
              ))}
            </span>
          </span>
        }
      >
        <Skeleton shape="block" width={200} height={SMALL_CONTROL_HEIGHT} radius="sm" />
      </RowSkeleton>
      <RowSkeleton lines={2}>
        <Skeleton shape="block" width={TOGGLE_SKELETON.width} height={TOGGLE_SKELETON.height} radius="pill" />
      </RowSkeleton>
    </div>
  );
}
