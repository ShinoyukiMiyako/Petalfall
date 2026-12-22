// 主页：打开启动器的第一屏。五卡错落布局：第一排 4:8 双大卡（问候与生涯卡、滚轮切换的「继续游玩」大卡），
// 第二排是游玩日历与固定的服务器，资讯在 wide 档也排在这一排，更窄时独占第三排。卡片保持微透底色、不加背景模糊，外壳铺在内容区底下的飘落花瓣从卡片后面隐约透出。
//
// 游玩记录在这里查一次，问候卡与日历共用，并共享「选中日期」与日历停留的月份。
// 游戏退出后状态层统一作废游玩记录的缓存，这里订阅着就会重取，刚结束的这一局随之进入问候卡与日历。

import { useMemo, useState } from "react";
import { useLoadingGate } from "../../lib/loading-gate";
import { useShell } from "../../shell/shell";
import { shallowArrayEqual, useLauncherSelector, useNow } from "../../state/launcher";
import { usePlayStats } from "../../state/queries/home";
import type { PageProps } from "../../state/route";
import type { SliceStatus } from "../../state/store";
import { Bento } from "../../ui/Bento";
import { monthOf } from "../../ui/CalendarHeatmap";
import { Page } from "../../ui/Page";
import { buildActivity, localDateKey, statsRange } from "./activity";
import { ContinueCard } from "./ContinueCard";
import { GreetingCard } from "./GreetingCard";
import { heroDeckInstances } from "./instances";
import { NewsCard } from "./NewsCard";
import { CalendarCard, type InstancesView } from "./PlayCards";
import type { PlayView } from "./play-view";
import { ServersCard } from "./ServersCard";
import s from "./home.module.css";

/**
 * 问候卡与日历里要按实例列表算的几块。列表第一次读完之前照加载门画骨架；读完过之后，读取出错时点重试的那一轮不再开门，
 * 留着上一次的结论，结果回来原位换掉：与大卡一样，不为重试先淡出成隐身的骨架、很快又失败时再淡回来。
 */
function useInstancesView(kind: SliceStatus["kind"]): InstancesView {
  const [settled, setSettled] = useState<Exclude<SliceStatus["kind"], "loading"> | null>(kind === "loading" ? null : kind);
  const outcome = kind === "loading" ? settled : kind;
  if (outcome !== settled) setSettled(outcome);
  const gate = useLoadingGate(outcome === null);
  return { view: gate.view, failed: outcome === "error" };
}

/** 从「实例 id\0开局时刻」切片还原每个实例最近一次开局时刻，只随会话增删变化，不随游戏运行日志变化。 */
function parseSessionStarts(entries: readonly string[]): Map<string, number> {
  const map = new Map<string, number>();
  for (const entry of entries) {
    const sep = entry.lastIndexOf("\0");
    if (sep < 0) continue;
    const id = entry.slice(0, sep);
    const at = Number(entry.slice(sep + 1));
    const prev = map.get(id);
    if (prev === undefined || at > prev) map.set(id, at);
  }
  return map;
}

export default function HomePage(_props: PageProps<"home">) {
  const { tier } = useShell();
  // 主页根与各张卡只订阅自己用到的那几片：游戏运行时日志每 100 ms 一批，整份订阅会让整块 bento 跟着重渲染
  const instancesKind = useLauncherSelector((s) => s.status.instances.kind);
  const instancesReady = instancesKind === "ready";
  const instancesView = useInstancesView(instancesKind);
  const instances = useLauncherSelector((s) => s.instances);
  const sessionEntries = useLauncherSelector(
    (s) => s.sessions.map((session) => `${session.instanceId}\0${session.startedAt}`),
    shallowArrayEqual,
  );
  const now = useNow(60_000);
  const today = localDateKey(now);

  const range = useMemo(() => statsRange(today), [today]);
  const stats = usePlayStats(range);
  const statsGate = useLoadingGate(stats.status === "loading");
  const activity = useMemo(() => (stats.status === "ready" ? buildActivity(stats.data, today) : null), [stats.status, stats.data, today]);

  let play: PlayView;
  if (stats.status === "error") play = { status: "error", error: stats.error, retry: stats.reload };
  else if (activity === null || statsGate.view === "skeleton") play = { status: "loading", gate: statsGate };
  else play = { status: "ready", activity };

  const [selected, setSelected] = useState(today);
  const [month, setMonth] = useState(() => monthOf(today));
  const pickDay = (date: string) => {
    setSelected(date);
    setMonth(monthOf(date));
  };

  const deck = useMemo(
    () => (instancesReady ? heroDeckInstances(instances, parseSessionStarts(sessionEntries)) : []),
    [instancesReady, instances, sessionEntries],
  );

  // 不足 wide 时服务器与日历同排、资讯独占下一排：先后跟着版面换，Tab 与读屏的次序才和看到的一致
  const news = <NewsCard key="news" span={{ compact: 12, wide: 4 }} />;
  const servers = <ServersCard key="servers" span={{ compact: 5, wide: 3 }} />;

  return (
    <Page className={s.home}>
      <Bento>
        <GreetingCard span={4} play={play} instances={instancesView} today={today} selected={selected} onPickDay={pickDay} />
        <ContinueCard span={8} deck={deck} />
        <CalendarCard span={{ compact: 7, wide: 5 }} play={play} instances={instancesView} today={today} month={month} onMonthChange={setMonth} selected={selected} onSelect={setSelected} />
        {tier === "wide" ? [news, servers] : [servers, news]}
      </Bento>
    </Page>
  );
}
