// 损坏实例剩下的出路对应的按钮：概览的损坏横幅与 Mod 页的「版本信息无法读取」共用，同一个实例在两处给的是同样的几个。

import { useState } from "react";
import { ACTION_ERROR, lockReason, MODPACK_REIMPORT_COPY, REINSTALL_LOADER_LABEL, REPAIR_EXIT_COPY } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { canReinstallLoader, lostLoaderLibrary, repairExit } from "../../domain/rules";
import { useNav } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import { reimportRoute } from "../../state/route";
import { Button } from "../../ui/Button";
import { HERO_COPY, OVERVIEW_COPY } from "./copy";
import type { InstanceOps } from "./ops";

export function BrokenActions({ inst, ops }: { inst: InstanceSummary; ops: InstanceOps }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const { go } = useNav();
  const [rescanning, setRescanning] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const exit = repairExit(inst);

  // 补全修不好：不给修复按钮，照剩下的出路给。重装加载器走的也是补全，同样会被拒，所以排在它前面判
  if (exit !== null) {
    if (exit.kind === "reimport")
      return (
        <>
          <Button icon="modpack" onClick={() => go(reimportRoute(inst))}>
            {MODPACK_REIMPORT_COPY.reimport}
          </Button>
          <Button variant="danger" icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
            {MODPACK_REIMPORT_COPY.deleteInstance}
          </Button>
        </>
      );
    if (exit.kind === "rescan") {
      // 版本 JSON 读不出来时文件可能完好：放开占用或修好权限后重读列表就读得出来，不在这里引人删除（删除照旧在头图菜单与设置页）
      const rescan = () => {
        setRescanning(true);
        void run(() => actions.refreshInstances(), ACTION_ERROR.refreshInstances).then(() => setRescanning(false));
      };
      return (
        <Button icon="refresh" loading={rescanning} onClick={rescan}>
          {REPAIR_EXIT_COPY.rescan}
        </Button>
      );
    }
    // 目录里有一份改个名就认得出的版本 JSON：改名不丢数据，排在前面；删除会把存档一起移进回收站，退到次一级的样式
    const to = exit.kind === "rename" ? exit.to : null;
    // 改名目标是后端按盘上的目录查重给的，排队中还没建出目录的新建、导入占位项它看不到：与设置页、头图的改名同一份校验，
    // 此刻改不成就带原因禁用，不让玩家点了才弹错误。名字校验的原因排在锁前面，与实例库横幅的改名一致：名字是状态容器发请求
    // 之前先拒的，锁放开了照样改不成，先说锁会让玩家白等
    const renameLock = lockReason(ops.locks.rename, "rename");
    const toError = to === null ? null : ops.nameError(to);
    const renameReason = toError !== null ? toError : renameLock;
    const rename = (name: string) => {
      setRenaming(true);
      void ops.rename(name).then(() => setRenaming(false));
    };
    return (
      <>
        {to !== null && (
          <Button icon="edit" loading={renaming} disabledReason={renameReason} onClick={() => rename(to)}>
            {REPAIR_EXIT_COPY.rename(to)}
          </Button>
        )}
        <Button variant={to === null ? "danger" : "ghost"} icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
          {HERO_COPY.delete}
        </Button>
      </>
    );
  }
  // 原因写着要重新安装加载器时按钮照着说：普通的「修复实例」看上去又是刚失败过的那件事
  if (lostLoaderLibrary(inst) && canReinstallLoader(inst))
    return (
      <Button icon="wrench" disabledReason={lockReason(ops.locks.repair, "reinstallLoader")} onClick={ops.reinstallLoader}>
        {REINSTALL_LOADER_LABEL}
      </Button>
    );
  return (
    <Button icon="wrench" disabledReason={ops.repairReason} onClick={ops.repair}>
      {OVERVIEW_COPY.repair}
    </Button>
  );
}
