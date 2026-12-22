// 实例详情：头图 + 六个标签页（概览 / Mod / 资源 / 设置 / 日志与历史 / 崩溃诊断），有插件面板时末尾另有「扩展」。
// 同一实例换标签不重新挂载页面（页面按实例 id 挂载），标签内容跟着路由走；切标签用 replace，后退不逐格退标签。
// 头图与标签条只用实例列表里的摘要先画出来，各个标签各自加载，任何一个都不等其他标签的数据。
// 新建、导入还没装好时标签内容换成安装说明（见 InstallStage），装好、扫到实例后自动换回。

import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useEffect, useId, useRef, useState } from "react";
import { fade, popMark } from "../../lib/motion";
import { useCompletionHold, useFinishing } from "../../lib/progress-display";
import { useNav, useShell } from "../../shell/shell";
import type { PlaceRequest } from "../../domain/local-files";
import { useLauncherSelector } from "../../state/launcher";
import { useLastCrash, useModUpdates, usePackUpdates } from "../../state/queries/instance";
import { invalidate } from "../../state/resource";
import type { InstanceTab, PageProps } from "../../state/route";
import { getInstance } from "../../state/selectors";
import { Badge } from "../../ui/Badge";
import { EntranceBlock, NAV_ANCHOR_ATTR, Page } from "../../ui/Page";
import { TabPanel, Tabs, type TabItem } from "../../ui/Tabs";
import { Tag } from "../../ui/Tag";
import { INSTANCE_TAB_LABEL } from "../../copy/flows";
import { launchView } from "../../launch/launchView";
import { CrashTab } from "./CrashTab";
import { PAGE_COPY } from "./copy";
import { ExtensionsTab, useExtensionsTab } from "./ExtensionsTab";
import { Hero } from "./Hero";
import { InstallStageTab } from "./InstallStage";
import styles from "./instance.module.css";
import { LogsTab } from "./LogsTab";
import { crashRanAfter, creationFinished, creationRef, creationRefEqual, heldInstallStage, installStage, isCrashActive, modpackSyncHolds, pageViewEqual, tabStep, updatablePacks } from "./model";
import { useJarRefusal } from "./mods-tab/useModList";
import { ModsTab } from "./ModsTab";
import { PlaceFilesModal } from "./PlaceFilesModal";
import { ResourcesTab } from "./ResourcesTab";
import { useInstanceOps } from "./ops";
import { OverviewTab } from "./OverviewTab";
import { SettingsTab } from "./SettingsTab";
import { IMPORTABLE_WORLDS_RESOURCE } from "./WorldOpsModals";

const TAB_ICON = {
  overview: "grid",
  mods: "mod",
  resources: "image",
  settings: "sliders",
  logs: "terminal",
  crash: "bug",
  extensions: "layers",
} as const;

const TAB_ORDER: readonly InstanceTab[] = ["overview", "mods", "resources", "settings", "logs", "crash"];
/** 「扩展」只在有插件面板时接在末尾；换标签的方向按这份全序列算，标签条上一时没有它也算得出。 */
const TAB_SEQUENCE: readonly InstanceTab[] = [...TAB_ORDER, "extensions"];

export default function InstancePage({ route }: PageProps<"instance">) {
  const { replace } = useNav();
  const { registerShortcut } = useShell();
  const tabsId = useId();
  // 按片订阅：整页只随本实例的摘要与启动视图的判定变；游戏日志每 100 ms 一批，只有日志标签的控制台订阅它。
  // 启动下载与安装、补全的进度同样频繁，只有画进度的部件各自订阅，视图里的进度字段可能是旧的（见 pageViewEqual）
  const inst = useLauncherSelector((s) => getInstance(s, route.id));
  const view = useLauncherSelector((s) => launchView(s, getInstance(s, route.id)), pageViewEqual);
  const ops = useInstanceOps(inst);
  useJarRefusal(inst, ops.modsReason);
  const [renaming, setRenaming] = useState(false);
  const creation= useLauncherSelector((s) => creationRef(s.tasks, route.id), creationRefEqual);
  const modpackSync = useLauncherSelector((s) => modpackSyncHolds(s.tasks, route.id));
  const actual = installStage(inst, creation, modpackSync);
  // 新建或导入还没装好：占位项盘上没有目录，扫到了的也只是装了一半的现场，按需查询一律不发
  const queryId = actual.kind === "none" ? inst.id : null;
  // 刚装完的那一拍照旧按在跑画：概览的安装横幅把进度推满、停一拍，再换成落地说明或正常内容
  const settling = useFinishing(creationFinished(creation), useCompletionHold());
  const stage = heldInstallStage(actual, creation, settling);
  const modded = inst.loader !== "vanilla";
  const crash = useLastCrash(queryId);
  const updates = useModUpdates(modded ? queryId : null);
  // 资源包与光影原版实例也有：与 Mod 一样打开实例页时查一次，「资源」标签挂「N 更新」
  const packUpdates = usePackUpdates(queryId);
  const packsOutdated = packUpdates.status === "ready" ? updatablePacks(packUpdates.data.origins).length : 0;
  // 头图与标签条只靠实例列表就能画：崩溃时刻先取列表里的，不等崩溃报告；报告到了且更新（列表还没重扫）时以报告为准
  const reportAt = crash.status === "ready" && crash.data !== null ? crash.data.at : null;
  const crashAt = inst.lastCrashAt === null ? reportAt : reportAt === null ? inst.lastCrashAt : Math.max(inst.lastCrashAt, reportAt);
  // 停在本页时游戏又跑起来过：正常退出到实例列表重读出上次游玩之前，同一份崩溃不再把横幅与头图标记亮回来
  const [ranAfter, setRanAfter] = useState<number | null>(null);
  const ran = crashRanAfter(ranAfter, crashAt, view.kind);
  if (ran !== ranAfter) setRanAfter(ran);
  const crashActive = isCrashActive(crashAt, inst.lastPlayedAt, view.kind, ran);
  const live = view.kind === "loading" || view.kind === "running";
  // Mod 标签在上一次提交时挂没挂着徽标。没挂着时「N 更新」连同标签条的徽标外壳一起出现，外壳自己已从略小处弹出，
  // 里层再弹一次就是两层缩放相乘；挂着计数时外壳不动，换上来的「N 更新」才由里层弹出。页面挂载时为假，首屏不弹
  const modsBadged = useRef(false);
  const chip = useReducedMotionConfig() === true ? popMark.reduced : popMark.glyph;
  // 完成通知的「查看」带来「打开整合包的更新记录」：记录在概览的整合包卡上，先按概览画，由概览接手后从路由里去掉
  const openModpackHistory = route.open === "modpack-history";
  // 路由指着不显示的「扩展」标签时按概览画，并把路由换成概览
  const extensions = useExtensionsTab(route.tab === "extensions");
  const tab: InstanceTab = openModpackHistory || (route.tab === "extensions" && !extensions.shown) ? "overview" : route.tab;
  useEffect(() => {
    if (!openModpackHistory && tab !== route.tab) replace({ page: "instance", id: inst.id, tab });
  }, [openModpackHistory, tab, route.tab, inst.id, replace]);

  // 换标签时新面板从标签条上所在的那一侧进来：按新旧标签的先后定方向，渲染期间换算，面板挂载时就读到
  const [shownTab, setShownTab] = useState(tab);
  const [panelDir, setPanelDir] = useState<1 | -1>(1);
  if (tab !== shownTab) {
    setShownTab(tab);
    setPanelDir(tabStep(TAB_SEQUENCE, shownTab, tab));
  }

  // 新建、导入装好、标签内容第一次换成正常内容的那一刻：新内容淡入，不在同一帧硬切。之后换标签只走面板自己的切换
  const stageWas = useRef(stage.kind);
  const landed = stageWas.current !== "none" && stage.kind === "none";
  useEffect(() => {
    stageWas.current = stage.kind;
  });

  const onTab = (tab: InstanceTab) => replace({ page: "instance", id: inst.id, tab });
  const onModpackHistoryOpened = () => replace({ page: "instance", id: inst.id, tab: "overview" });

  const badgeOf = (tab: InstanceTab) => {
    if (tab === "mods" && modded) {
      // 计数换成「N 更新」时那一格换了一件事：新标签弹出来；标签变宽挤开的后面几个标签由标签条的让位滑过去
      if (updates.status === "ready" && updates.data.candidates.length > 0)
        return (
          <motion.span key="updates" className={styles.tabBadge} initial={modsBadged.current ? chip.initial : false} animate={chip.animate}>
            <Tag tone="accent" size="sm">
              {PAGE_COPY.updatesBadge(updates.data.candidates.length)}
            </Tag>
          </motion.span>
        );
      return inst.modCount === null ? undefined : <Badge key="count" count={inst.modCount} />;
    }
    if (tab === "resources" && packsOutdated > 0)
      return (
        <Tag tone="accent" size="sm">
          {PAGE_COPY.updatesBadge(packsOutdated)}
        </Tag>
      );
    if (tab === "logs" && live)
      return (
        <Tag tone="accent" size="sm">
          {PAGE_COPY.liveBadge}
        </Tag>
      );
    if (tab === "crash" && crashActive && crash.status === "ready" && crash.data !== null) {
      const n = crash.data.diagnoses.length;
      return n > 0 ? <Badge count={n} tone="danger" /> : <Badge tone="danger" />;
    }
    return undefined;
  };

  const items: TabItem<InstanceTab>[] = (extensions.shown ? TAB_SEQUENCE : TAB_ORDER).map((t) => ({ value: t, label: INSTANCE_TAB_LABEL[t], icon: TAB_ICON[t], badge: badgeOf(t) }));
  useEffect(() => {
    modsBadged.current = items.some((item) => item.value === "mods" && item.badge !== undefined);
  });

  // F2 就地改名：改名被锁住（游戏运行、安装或改动中）时不登记，按了也不进改名；焦点在输入框里时外壳不分发
  const renameLocked = ops.locks.rename !== null;
  useEffect(() => {
    if (renameLocked) return;
    return registerShortcut({ key: "F2" }, () => setRenaming(true));
  }, [registerShortcut, renameLocked]);

  // 启动失败的「重命名实例」带着改名进页：接手后从路由里去掉。此刻改名被锁住就只到页面，不留着等锁放开再突然冒出输入框
  const openRename = route.open === "rename";
  useEffect(() => {
    if (!openRename) return;
    if (!renameLocked) setRenaming(true);
    replace({ page: "instance", id: inst.id, tab });
  }, [openRename, renameLocked, inst.id, tab, replace]);

  // 拖进窗口、或导入整合包时选到的存档与包带着「放进哪个实例」进页：接手后从路由里去掉，后退、前进不再弹出
  const placeRequest = route.place;
  const [placing, setPlacing] = useState<{ seq: number; request: PlaceRequest } | null>(null);
  // 每次打开一个新键：上一个还在退场时不与它混成一个
  const placeSeq = useRef(0);
  useEffect(() => {
    if (placeRequest === undefined) return;
    // 同一个文件改过之后再拖进来要重新读，不用上次查找存档的结果
    if (placeRequest.kind === "world") invalidate(IMPORTABLE_WORLDS_RESOURCE);
    placeSeq.current += 1;
    setPlacing({ seq: placeSeq.current, request: placeRequest });
    replace({ page: "instance", id: inst.id, tab });
  }, [placeRequest, inst.id, tab, replace]);

  return (
    <Page className={styles.page}>
      <Hero inst={inst} queryId={queryId} ops={ops} view={view} crashActive={crashActive} renaming={renaming} onRenamingChange={setRenaming} />
      {/* 标签条这一行是一级区块，和头图、面板一起按序号入场；也是换标签时外壳滚回的锚点 */}
      <EntranceBlock className={styles.tabBar} {...{ [NAV_ANCHOR_ATTR]: "" }}>
        <Tabs id={tabsId} value={tab} onChange={onTab} items={items} ariaLabel={PAGE_COPY.tabsLabel} />
      </EntranceBlock>
      <TabPanel tabsId={tabsId} value={tab} from={{ axis: "x", dir: panelDir }} className={styles.panel}>
        {/* 原版实例的 Mod 标签也换：装了一半的目录还没写版本 JSON，扫出来一律像原版，按加载器分流会把 Fabric 实例说成原版 */}
        {stage.kind !== "none" ? (
          <InstallStageTab tab={tab} instanceId={inst.id} stage={stage} />
        ) : (
          <motion.div initial={landed ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
            {tab === "overview" && (
              <OverviewTab
                inst={inst}
                queryId={queryId}
                ops={ops}
                view={view}
                crash={crash}
                crashAt={crashAt}
                crashActive={crashActive}
                updates={updates}
                onTab={onTab}
                openModpackHistory={openModpackHistory}
                onModpackHistoryOpened={onModpackHistoryOpened}
              />
            )}
            {tab === "mods" && <ModsTab inst={inst} queryId={queryId} ops={ops} updates={updates} />}
            {tab === "resources" && <ResourcesTab inst={inst} queryId={queryId} ops={ops} updates={packUpdates} />}
            {tab === "settings" && <SettingsTab inst={inst} queryId={queryId} ops={ops} />}
            {tab === "logs" && <LogsTab inst={inst} queryId={queryId} ops={ops} />}
            {tab === "crash" && <CrashTab inst={inst} queryId={queryId} ops={ops} view={view} crash={crash} crashActive={crashActive} onTab={onTab} onRename={() => setRenaming(true)} />}
            {tab === "extensions" && <ExtensionsTab overview={extensions.overview} instanceId={queryId} />}
          </motion.div>
        )}
      </TabPanel>
      <AnimatePresence>{placing !== null && <PlaceFilesModal key={placing.seq} request={placing.request} home={inst.id} onClose={() => setPlacing(null)} />}</AnimatePresence>
    </Page>
  );
}
