// 不隔离的实例（默认档位下的原版正式版）升级或安装加载器之后改用自己的文件夹，共用的存档就看不到了：升级任务先把勾选的
// 共用存档连同游戏设置文件复制进实例自己的文件夹、转成隔离，再升级。升级弹窗与安装加载器弹窗都要列出共用的存档让玩家
// 勾选（默认全选），读取与勾选的状态在 useCarryWorlds 里，弹窗据它拼升级计划、算主按钮的禁用原因，列表由
// CarryWorldsPicker 画。原件不动，所以转隔离时不另做备份。

import { useState } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { useLoadingGate, type LoadingView } from "../../lib/loading-gate";
import { errorText } from "../../state/errors";
import { useInstanceContent, type InstanceContentDto, type WorldDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import { WorldPicker } from "../shared/world-picker/WorldPicker";
import { ADD_LOADER_COPY as COPY } from "./add-loader-copy";
import { worldName } from "./model";
import { UPGRADE_COPY } from "./upgrade-copy";
import styles from "./upgrade.module.css";

export interface CarryWorlds {
  /** 实例不隔离，升级前先转成隔离。为 false 时不读存档列表。 */
  carrying: boolean;
  /** 存档列表读到哪一步，加载门还亮着加载态时按 loading 算；不转隔离为 null。 */
  status: "loading" | "error" | "ready" | null;
  /** 交给升级计划的 carryWorlds：勾着的存档文件夹名；不转隔离为 null。 */
  picked: string[] | null;
  /** 会让列表换尺寸的状态，拼进弹窗的 layoutKey。 */
  layoutKey: string;
  // 以下给 CarryWorldsPicker 画列表
  view: LoadingView;
  content: ResourceResult<InstanceContentDto>;
  worlds: WorldDto[] | null;
  setPicked(next: ReadonlySet<string>): void;
}

export function useCarryWorlds(inst: Pick<InstanceSummary, "id" | "isolated">): CarryWorlds {
  const carrying = inst.isolated === false;
  const content = useInstanceContent(carrying ? inst.id : null);
  const gate = useLoadingGate(carrying && content.status === "loading");
  // 记没勾的：读到时默认全选
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const worlds = gate.view === "content" && content.status === "ready" ? content.data.worlds : null;
  const status = !carrying ? null : content.status === "error" ? "error" : worlds === null ? "loading" : "ready";
  return {
    carrying,
    status,
    picked: carrying ? (worlds === null ? [] : worlds.filter((w) => !excluded.has(w.dir_name)).map((w) => w.dir_name)) : null,
    layoutKey: [carrying, gate.view, content.status, worlds === null ? 0 : worlds.length].join("|"),
    view: gate.view,
    content,
    worlds,
    setPicked: (next) => {
      if (worlds === null) throw new Error("存档列表还没读到时不能勾选");
      setExcluded(new Set(worlds.filter((w) => !next.has(w.dir_name)).map((w) => w.dir_name)));
    },
  };
}

export interface CarryWorldsPickerProps {
  carry: CarryWorlds;
  /** 列表上方的说明：转隔离的是此实例还是副本，说法不同。 */
  hint: string;
}

/** 说明、共用存档的勾选列表，以及哪些会一并复制、哪些不会。只在 carry.carrying 时画。 */
export function CarryWorldsPicker({ carry, hint }: CarryWorldsPickerProps) {
  const { content, worlds } = carry;
  return (
    <>
      <p className={styles.hint}>{hint}</p>
      <Loadable view={carry.view} skeleton={<Skeleton shape="text" lines={3} />} busyLabel={UPGRADE_COPY.reading}>
        {() => {
          if (content.status === "error") {
            return (
              <Callout
                tone="danger"
                announce
                action={
                  <Button variant="ghost" size="sm" onClick={content.reload}>
                    {COPY.retry}
                  </Button>
                }
              >
                {COPY.worldsError(errorText(content.error))}
              </Callout>
            );
          }
          if (worlds === null) throw new Error("加载门已放行，存档列表却还没有结果");
          if (worlds.length === 0) return <p className={styles.hint}>{COPY.noWorlds}</p>;
          const items = worlds.map((w) => ({ key: w.dir_name, name: worldName(w), sizeBytes: w.size_bytes, lastPlayed: w.last_played }));
          return <WorldPicker items={items} picked={new Set(carry.picked)} onChange={carry.setPicked} />;
        }}
      </Loadable>
      <p className={styles.hint}>{COPY.carriedSettings}</p>
      <p className={styles.hint}>{COPY.notCarried}</p>
    </>
  );
}
