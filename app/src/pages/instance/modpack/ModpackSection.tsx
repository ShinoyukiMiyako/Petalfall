// 概览页的整合包区块。平台整合包（Modrinth、CurseForge）画可更新的整合包卡，连同差异摘要、更新记录、回到上一版与改用
// 整合包的配置几个弹窗；签名整合包画自己的卡，连同更新记录与改用整合包的配置：
// 区块持有选中的目标版本与各弹窗的开关，卡与弹窗只经属性往来。本地文件导入的整合包只画不检查更新的卡，不取整合包状态、
// 不挂弹窗；打开时请后端按包文件补认一次平台来源，认出来后实例列表重读，区块随之换成可更新的那张卡。
// 弹窗一直挂着、只切 open：关上后退场画完才收起，差异摘要的目标版本在关着时留着上一次的值供退场画完。
// 完成通知的「查看」经路由带来「打开更新记录」：区块打开记录后交回页面，由页面把它从路由里去掉。

import { useEffect, useState } from "react";
import type { InstanceSummary } from "../../../domain/adapt";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { modpackVersionsKey, useModpackSyncStatus, type ModpackVersionDto } from "../../../state/queries/modpack";
import { invalidateSignedStatus } from "../../../state/queries/pack-signed-card";
import { invalidate } from "../../../state/resource";
import { ResubscribeSigned } from "../../shared/subscribe-signed/ResubscribeSigned";
import type { InstanceOps } from "../ops";
import { SIGNED_PACK_COPY } from "../signed-pack-copy";
import { SignedPackCard } from "../SignedPackCard";
import { AdoptModal } from "./AdoptModal";
import { updateBlockReason, versionName } from "./card-model";
import { MODPACK_CARD_COPY } from "./copy";
import { HistoryModal } from "./HistoryModal";
import { ModpackCard, UncheckedModpackCard } from "./ModpackCard";
import { PlanModal } from "./PlanModal";
import { RollbackModal } from "./RollbackModal";
import type { PlanModalProps } from "./types";

export interface ModpackSectionProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  /** 路由要求打开更新记录（整合包更新、回滚完成通知的「查看」）；可更新平台整合包与签名档整合包接这个要求。 */
  openHistory: boolean;
  /** 已按 openHistory 打开了更新记录：页面把它从路由里去掉。 */
  onHistoryOpened(): void;
}

export function ModpackSection(props: ModpackSectionProps) {
  if (props.inst.signedPack === true) return <SignedSection {...props} />;
  const pack = props.inst.modpack;
  if (pack === null) throw new Error(`实例 ${props.inst.id} 没有整合包记录，不画整合包区块`);
  if (pack.platform === null) return <LocalSection inst={props.inst} ops={props.ops} />;
  return <UpdatableSection {...props} />;
}

/**
 * 本地文件导入的整合包。补认写的是整合包记录，与改跟随级别同一把锁：实例在安装、补全、改名、删除、移动或复制时先不问，
 * 空下来再问。后端认不出、没连上平台都只回「没认出」，卡照旧；报上来的错是本机的（读不了账本等），照常通知。
 */
function LocalSection({ inst, ops }: Pick<ModpackSectionProps, "inst" | "ops">) {
  const actions = useLauncherActions();
  const run = useRunner();
  const writable = ops.settingsReason === undefined;
  useEffect(() => {
    if (!writable) return;
    void run(() => actions.identifyModpackOrigin(inst.id), MODPACK_CARD_COPY.actionError.identify);
  }, [inst.id, writable]);
  return <UncheckedModpackCard inst={inst} />;
}

function SignedSection({ inst, queryId, ops, openHistory, onHistoryOpened }: ModpackSectionProps) {
  const status = useModpackSyncStatus(queryId);
  const { confirm } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const [resubscribeOpen, setResubscribeOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [adoptOpen, setAdoptOpen] = useState(false);
  const rollbackLock = status.status === "ready" ? updateBlockReason(ops, status.data, inst) : ops.modpackUpdateReason;

  useEffect(() => {
    if (!openHistory) return;
    setResubscribeOpen(false);
    setAdoptOpen(false);
    setHistoryOpen(true);
    onHistoryOpened();
  }, [openHistory]);

  // 记录里点「改用整合包的配置」：先关记录再开改用确认，两层弹窗不叠着
  const adoptFromHistory = () => {
    setHistoryOpen(false);
    setAdoptOpen(true);
  };

  const rollbackFromHistory = () => {
    setHistoryOpen(false);
    const target = status.status === "ready" ? status.data.rollback_target : null;
    if (target === null) return;
    const fromLabel = versionName(status.status === "ready" ? status.data.current : null);
    const toLabel = versionName(target.version);
    void (async () => {
      const ok = await confirm({
        title: SIGNED_PACK_COPY.rollbackTitle,
        body: SIGNED_PACK_COPY.rollbackBody(fromLabel, toLabel),
        confirmLabel: SIGNED_PACK_COPY.rollbackConfirm,
      });
      if (!ok) return;
      await run(
        () =>
          actions.rollbackModpack({
            instanceId: inst.id,
            packName: inst.name,
            fromVersion: status.status === "ready" ? (status.data.current?.version_number ?? null) : null,
            toVersion: target.version.version_number,
            backupId: target.backup_id,
            allowUnlisted: true,
          }),
        SIGNED_PACK_COPY.actionError.rollback,
      );
    })();
  };

  return (
    <>
      <SignedPackCard
        inst={inst}
        queryId={queryId}
        ops={ops}
        onResubscribe={() => setResubscribeOpen(true)}
        onOpenHistory={() => setHistoryOpen(true)}
        updateLock={rollbackLock}
      />
      <ResubscribeSigned
        instanceId={inst.id}
        open={resubscribeOpen}
        onClose={() => setResubscribeOpen(false)}
        onCompleted={() => {
          setResubscribeOpen(false);
          invalidateSignedStatus(inst.id);
        }}
      />
      <HistoryModal
        open={historyOpen}
        inst={inst}
        queryId={queryId}
        rollbackLock={rollbackLock}
        onClose={() => setHistoryOpen(false)}
        onRollback={rollbackFromHistory}
        onAdopt={adoptFromHistory}
      />
      <AdoptModal open={adoptOpen} inst={inst} queryId={queryId} packName={inst.name} lock={rollbackLock} onClose={() => setAdoptOpen(false)} />
    </>
  );
}

function UpdatableSection({ inst, queryId, ops, openHistory, onHistoryOpened }: ModpackSectionProps) {
  const pack = inst.modpack;
  if (pack === null) throw new Error(`实例 ${inst.id} 没有整合包记录，不画可更新的整合包区块`);
  // 与卡订阅同一个 key，不多发请求：「回到上一版」此刻能不能点要看上次的操作是否未完成
  const status = useModpackSyncStatus(queryId);
  const [planTarget, setPlanTarget] = useState<PlanModalProps["target"]>(null);
  const [planOpen, setPlanOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [rollbackOpen, setRollbackOpen] = useState(false);
  const [adoptOpen, setAdoptOpen] = useState(false);
  // 与卡上「回到上一版」同一口径：实例的锁与损坏、上次的整合包操作未完成、关了版本隔离。状态没读到时只看实例的锁，
  // 回滚确认自己会等状态读到再放开确认键
  const rollbackLock = status.status === "ready" ? updateBlockReason(ops, status.data, inst) : ops.modpackUpdateReason;

  // 只在要求出现的那一刻接手一次；交回的回调每次渲染都是新的，不作依赖。别的弹窗开着时先关上，两层弹窗不叠着
  useEffect(() => {
    if (!openHistory) return;
    setPlanOpen(false);
    setRollbackOpen(false);
    setAdoptOpen(false);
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

  const adoptFromHistory = () => {
    setHistoryOpen(false);
    setAdoptOpen(true);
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
        onAdopt={adoptFromHistory}
      />
      <RollbackModal open={rollbackOpen} inst={inst} queryId={queryId} lock={rollbackLock} onClose={() => setRollbackOpen(false)} />
      <AdoptModal open={adoptOpen} inst={inst} queryId={queryId} packName={pack.name} lock={rollbackLock} onClose={() => setAdoptOpen(false)} />
    </>
  );
}
