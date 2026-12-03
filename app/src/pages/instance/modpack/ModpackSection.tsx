// 概览页的整合包区块。平台整合包（Modrinth、CurseForge）画可更新的整合包卡，连同差异摘要、更新记录与回到上一版三个弹窗：
// 区块持有选中的目标版本与各弹窗的开关，卡与弹窗只经属性往来。本地文件导入的整合包只画不检查更新的卡，不取整合包状态、
// 不挂弹窗。
// 三个弹窗一直挂着、只切 open：关上后退场画完才收起，差异摘要的目标版本在关着时留着上一次的值供退场画完。
// 完成通知的「查看」经路由带来「打开更新记录」：区块打开记录后交回页面，由页面把它从路由里去掉。

import { useEffect, useState } from "react";
import type { InstanceSummary } from "../../../domain/adapt";
import { modpackVersionsKey, useModpackSyncStatus, type ModpackVersionDto } from "../../../state/queries/modpack";
import { invalidate } from "../../../state/resource";
import type { InstanceOps } from "../ops";
import { updateBlockReason } from "./card-model";
import { HistoryModal } from "./HistoryModal";
import { ModpackCard, UncheckedModpackCard } from "./ModpackCard";
import { PlanModal } from "./PlanModal";
import { RollbackModal } from "./RollbackModal";
import type { PlanModalProps } from "./types";

export interface ModpackSectionProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  /** 路由要求打开更新记录（整合包更新、回滚完成通知的「查看」）；只有可更新的整合包卡接这个要求。 */
  openHistory: boolean;
  /** 已按 openHistory 打开了更新记录：页面把它从路由里去掉。 */
  onHistoryOpened(): void;
}

export function ModpackSection(props: ModpackSectionProps) {
  const pack = props.inst.modpack;
  if (pack === null) throw new Error(`实例 ${props.inst.id} 没有整合包记录，不画整合包区块`);
  if (pack.platform === null) return <UncheckedModpackCard inst={props.inst} />;
  return <UpdatableSection {...props} />;
}

function UpdatableSection({ inst, queryId, ops, openHistory, onHistoryOpened }: ModpackSectionProps) {
  // 与卡订阅同一个 key，不多发请求：「回到上一版」此刻能不能点要看上次的操作是否未完成
  const status = useModpackSyncStatus(queryId);
  const [planTarget, setPlanTarget] = useState<PlanModalProps["target"]>(null);
  const [planOpen, setPlanOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [rollbackOpen, setRollbackOpen] = useState(false);
  // 与卡上「回到上一版」同一口径：实例的锁与损坏、上次的整合包操作未完成、关了版本隔离。状态没读到时只看实例的锁，
  // 回滚确认自己会等状态读到再放开确认键
  const rollbackLock = status.status === "ready" ? updateBlockReason(ops, status.data, inst) : ops.modpackUpdateReason;

  // 只在要求出现的那一刻接手一次；交回的回调每次渲染都是新的，不作依赖。别的弹窗开着时先关上，两层弹窗不叠着
  useEffect(() => {
    if (!openHistory) return;
    setPlanOpen(false);
    setRollbackOpen(false);
    setHistoryOpen(true);
    onHistoryOpened();
  }, [openHistory]);

  const plan = (target: ModpackVersionDto, expectedPackHash: string | null = null) => {
    setPlanTarget({
      versionId: target.version.version_id,
      versionNumber: target.version.version_number,
      ...(expectedPackHash === null ? {} : { expectedPackHash }),
    });
    setPlanOpen(true);
  };

  // 回滚确认按版本表判断上一版还在不在平台上，卡上早先读到的那份可能已经过时（上一版之后被撤下），照它算会不给勾选、
  // 确认后被后端拒掉，再打开还是同一份。每次打开前先让版本表失效：卡订阅着时就地重取，没人订阅时丢掉，弹窗等新的一份回来
  const openRollback = () => {
    if (queryId !== null) invalidate(modpackVersionsKey(queryId));
    setRollbackOpen(true);
  };

  // 记录里点「回到上一版」：先关记录再开回滚确认，两层弹窗不叠着
  const rollbackFromHistory = () => {
    setHistoryOpen(false);
    openRollback();
  };

  return (
    <>
      <ModpackCard inst={inst} queryId={queryId} ops={ops} onPlan={plan} onOpenHistory={() => setHistoryOpen(true)} onRollback={openRollback} />
      <PlanModal open={planOpen} inst={inst} queryId={queryId} target={planTarget} lock={ops.modpackUpdateReason} onClose={() => setPlanOpen(false)} />
      <HistoryModal
        open={historyOpen}
        inst={inst}
        queryId={queryId}
        rollbackLock={rollbackLock}
        onClose={() => setHistoryOpen(false)}
        onRollback={rollbackFromHistory}
      />
      <RollbackModal open={rollbackOpen} inst={inst} queryId={queryId} lock={rollbackLock} onClose={() => setRollbackOpen(false)} />
    </>
  );
}
