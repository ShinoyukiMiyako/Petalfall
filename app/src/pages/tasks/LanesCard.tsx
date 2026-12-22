// 并行通道卡：三条通道各在下什么，空出的通道画虚线框；末行交代还有多少在排队。
//
// 通道粘住任务（model 的 laneSlots）：别的任务结束不会让它换道。通道里换了人（空闲换成任务、任务收尾后让给下一个）时，
// 旧内容原地淡出、新内容从下方落进同一格，两者叠在一起交接，通道不变高。
// compact 档不画这张卡，只留占用与排队数一行（LanesUsage），写在吞吐卡里：各通道在下什么、下到哪，下面的列表行都有，还能暂停与取消。

import { AnimatePresence, motion, useIsPresent, useReducedMotionConfig, type Variants } from "framer-motion";
import { useState, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { TASK_STATUS_LABEL } from "../../copy/flows";
import type { Task } from "../../domain/types";
import { lineSwap, lineSwapFade } from "../../lib/motion";
import { useMounted } from "../../lib/useMounted";
import { useLauncherSelector } from "../../state/launcher";
import { progressTrack, titleWithInstance } from "../../state/tasks";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { ProgressBar } from "../../ui/ProgressBar";
import { QUEUE_DOTS_MAX } from "./constants";
import { TASKS_COPY } from "./copy";
import { laneSlots, NO_LANES } from "./model";
import { SmoothPercent } from "../../ui/SmoothPercent";
import styles from "./tasks.module.css";

export interface LanesCardProps {
  running: readonly Task[];
  /** 刚完成、还在收尾的任务：留在原来的通道里把进度条推满，收尾结束才让出通道。 */
  finishing: readonly Task[];
  queued: readonly Task[];
}

/** 通道里的一份内容。换人后旧的那份还在原处淡出，这段时间它已经不是这条通道：不可交互，读屏也不再读它。 */
function LaneFace({ variants, enter, children }: { variants: Variants; enter: boolean; children: ReactNode }) {
  const present = useIsPresent();
  return (
    <motion.div className={styles.laneFace} inert={!present} variants={variants} initial={enter ? "enter" : false} animate="show" exit="leave">
      {children}
    </motion.div>
  );
}

/**
 * 通道里的一个任务。退场中的那份 props 停在离开前的那次渲染（AnimatePresence 冻结）。减少动画时没有收尾这一拍
 * （useCompletionHold 为 0），任务完成的那一刻就让出通道，冻结下来的是完成前最后一次上报的进度，淡出时停在不满的格上。
 * 所以退场中按任务 id 读实时任务，已完成就按 1 画，与有收尾这一拍时让出前的样子相同。在场的不读：页面每次都给最新的任务。
 * 最后一个任务结束时退场的是整张卡（cardLeaving），通道自己没有换人，冻结的样子一样要这样补。
 */
function LaneTask({ task: placed, cardLeaving }: { task: Task; cardLeaving: boolean }) {
  const present = useIsPresent();
  const leaving = cardLeaving || !present;
  // 读不到时沿用上一次读到的：淡出途中任务被「清除已结束」拿掉，照拿掉前的样子淡完，不倒回完成前的进度
  const live = useLauncherSelector(
    (s) => (leaving ? s.tasks.find((t) => t.id === placed.id) : undefined),
    (prev, next) => next === undefined || prev === next,
  );
  const landed = leaving && live !== undefined && live.status === "done";
  const task = landed ? live : placed;
  const progress = landed ? 1 : task.progress;
  const track = progressTrack(task);
  const paused = task.status === "paused";
  const name = titleWithInstance(task);
  return (
    <div className={styles.laneBody}>
      <div className={styles.laneTitle}>
        <span className={styles.laneName} title={name}>
          {name}
        </span>
        {/* 与任务行一样写出「已暂停」，不只靠色调区分；读屏从进度条的名称里听到，这里不再重复念 */}
        {paused && (
          <span className={styles.laneState} aria-hidden="true">
            {TASK_STATUS_LABEL.paused}
          </span>
        )}
        <SmoothPercent className={styles.lanePct} value={progress} track={track} />
      </div>
      {/* 暂停着的与任务行同一色调：通道还占着，只是不在下载 */}
      <ProgressBar
        value={progress}
        tone={paused ? "warn" : "accent"}
        size="sm"
        track={track}
        label={paused ? TASKS_COPY.lanes.pausedProgressLabel(name) : TASKS_COPY.lanes.progressLabel(name)}
      />
    </div>
  );
}

/** compact 档的一行：占了几条通道、还有几个在排队。暂停着的也占着通道，与页头的数对得上。 */
export function LanesUsage({ running, queued }: { running: number; queued: number }) {
  return (
    <span className={styles.lanesUsage}>
      <Icon name="layers" size={14} />
      {TASKS_COPY.lanes.usage(running, queued)}
    </span>
  );
}

const laneIds = (lanes: readonly (Task | null)[]) => lanes.map((t) => (t === null ? null : t.id));
const sameIds = (a: readonly (string | null)[], b: readonly (string | null)[]) => a.every((id, i) => id === b[i]);

export function LanesCard({ running, finishing, queued }: LanesCardProps) {
  const [occupants, setOccupants] = useState(() => laneIds(laneSlots(NO_LANES, running, finishing)));
  const lanes = laneSlots(occupants, running, finishing);
  const ids = laneIds(lanes);
  if (!sameIds(ids, occupants)) setOccupants(ids);
  // 挂载时就在的通道内容跟着页面入场，不另播换人
  const mounted = useMounted();
  // 减少动画时通道换人只交叉淡化：位移在那里一步到位，旧行会先跳一下再淡出
  const swap = useReducedMotionConfig() === true ? lineSwapFade : lineSwap;
  const leaving = !useIsPresent();
  const queuedText = TASKS_COPY.lanes.queued(queued.length);

  return (
    <Card>
      <CardHeader title={TASKS_COPY.lanes.title} subtitle={TASKS_COPY.lanes.subtitle} icon="layers" level={2} />
      <ol className={styles.lanes}>
        {lanes.map((task, i) => (
          // 通道是固定的三个位置，按位置作 key；里面换人由下面按任务作 key 的那一层交接
          <li key={i} className={styles.lane} data-busy={task === null ? undefined : ""}>
            <span className={styles.laneNo} aria-hidden="true">
              {i + 1}
            </span>
            <div className={styles.laneSlot}>
              <AnimatePresence>
                <LaneFace key={task === null ? "idle" : task.id} variants={swap} enter={mounted.current}>
                  {task === null ? <span className={styles.laneIdle}>{TASKS_COPY.lanes.idle}</span> : <LaneTask task={task} cardLeaving={leaving} />}
                </LaneFace>
              </AnimatePresence>
            </div>
          </li>
        ))}
      </ol>
      <p className={styles.queueLine}>
        {queued.length > 0 ? (
          <>
            <span className={styles.queueDots} aria-hidden="true">
              {queued.slice(0, QUEUE_DOTS_MAX).map((q) => (
                <span key={q.id} className={styles.queueDot} />
              ))}
            </span>
            {/* 窄窗口里放不下就省略，不折成两行：这张卡定了总览行的高度，折行会把下面的筛选与列表推下去 */}
            <span className={styles.queueText} title={queuedText}>
              {queuedText}
            </span>
          </>
        ) : (
          <>
            <Icon name="check-circle" size={14} />
            <span className={styles.queueText}>{TASKS_COPY.lanes.none}</span>
          </>
        )}
      </p>
    </Card>
  );
}
