// 问候与生涯卡：日期、问候与当前账户、右上角半透明樱花枝、下载摘要、生涯累计与今日/常玩加载器、近 7 天花期、右侧角色立绘。
//
// 账户、实例列表与游玩记录各自晚到：名字、账户标签与统计数字各是加载区，骨架逐行与内容同高，到了叠放交叉淡化。
// 骨架一旦出现至少停留一段：停留期间名字、立绘与标签都不提前露出来，和骨架同一刻换上。
// 问候语与数据无关，首帧就在，加载与出错期间也一直是这一页的 h1，读屏按标题导航找得到。

import { AnimatePresence, motion } from "framer-motion";
import { useEffect, useState } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { BlossomBranch } from "../../art/illustrations/BlossomBranch";
import { PetalGround } from "../../art/illustrations/PetalGround";
import { AccountFigure } from "../../art/skin/AccountFigure";
import { BOOT_SLICE_ERROR, LOADER_NAME, accountKindLabel } from "../../copy/flows";
import type { Account, InstanceSummary } from "../../domain/adapt";
import { formatPlaytime } from "../../domain/format";
import type { Task } from "../../domain/types";
import { useLoadingGate } from "../../lib/loading-gate";
import { fade } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { cx } from "../../lib/util";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import { skinSource, useSkinInfo } from "../../state/queries/home";
import { activeAccount, activeSessions, activeTasks } from "../../state/selectors";
import { allPaused, DOWNLOADS_WHEN_RUNNING } from "../../state/tasks";
import type { SliceStatus } from "../../state/store";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Card, type ResponsiveValue } from "../../ui/Card";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { ProgressBar } from "../../ui/ProgressBar";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Tooltip } from "../../ui/Tooltip";
import { minutesOn, shortHours, streakDays, topLoader, totalPlaytime, type PlayActivity } from "./activity";
import { type DownloadCounts, HOME_COPY, downloadsLine, greeting } from "./copy";
import { FitText } from "./FitText";
import { GREET_BRANCH_SIZE, SKELETON_SIZE } from "./layout";
import { WeekBloom, type InstancesView } from "./PlayCards";
import type { PlayView } from "./play-view";
import s from "./home.module.css";

const ACCOUNT_ICON: Readonly<Record<Account["kind"], IconName>> = { microsoft: "shield", offline: "user", authlib: "server" };

export interface GreetingCardProps {
  span: ResponsiveValue;
  play: PlayView;
  instances: InstancesView;
  today: string;
  selected: string;
  onPickDay: (date: string) => void;
}

export function GreetingCard({ span, play, instances, today, selected, onPickDay }: GreetingCardProps) {
  const actions = useLauncherActions();
  const { go } = useNav();
  const { tier } = useShell();
  const run = useRunner();
  const now = useNow(60_000);
  const date = new Date(now);
  const list = useLauncherSelector((s) => s.instances);
  const accounts = useLauncherSelector((s) => s.status.accounts);
  const account = useLauncherSelector((s) => (s.status.accounts.kind === "ready" ? activeAccount(s) : null));
  // 上一次落定的读取结果。读取出错后点重试的这一轮不开加载门：出错的那一行留在原处、重试按钮转圈，结果回来再原位换掉。
  // 不这样做的话那一行一点就收起换成骨架，300 ms 内又失败时再重新出现，整块闪一下
  const [settled, setSettled] = useState<SliceStatus | null>(accounts.kind === "loading" ? null : accounts);
  if (accounts.kind !== "loading" && accounts !== settled) setSettled(accounts);
  const retrying = accounts.kind === "loading" && settled !== null && settled.kind === "error";
  const accountGate = useLoadingGate(accounts.kind === "loading" && !retrying);
  // 画出来的账户：骨架还在（加载中或最短停留没满）时一律当作还没到，名字、立绘、底栏让位与骨架同一刻换上
  const shown = accountGate.view === "content" ? account : null;
  const mounted = useMounted();
  // 名字一行随账户出没（没有账户、读取出错时不占这一行），下面的账户行沿 settle 滑到新位置
  const bodyRef = useReflow<HTMLDivElement>();
  // 只订阅下载行的文字、是否全都暂停着与平均进度：它们随下载进度变是应当的，别的状态变化不让问候卡重渲染
  const downloadsTitle = useLauncherSelector((s) => {
    const tasks = activeTasks(s);
    return tasks.length === 0 ? null : downloadsLine(downloadCounts(tasks));
  });
  // 开始了的全都暂停着时进度条换成 warn，与下载入口的总进度环、下载任务页的吞吐卡一致
  const stalled = useLauncherSelector((s) => allPaused(activeTasks(s)));
  const taskProgress = useLauncherSelector((s) => {
    const tasks = activeTasks(s);
    return tasks.length === 0 ? null : tasks.reduce((t, task) => t + task.progress, 0) / tasks.length;
  });

  const skin = useSkinInfo(account === null ? null : account.uuid);
  const figure = skinSource(skin);
  const mannequin = figure === null;
  const skinError = skin.status === "error" ? skin.error : null;
  useEffect(() => {
    // 皮肤拿不到时画默认皮肤或人偶立绘是既定的回落，不弹通知（网络失败、没有皮肤后端已经折成默认皮肤）；
    // 走到这里的是账户库读取一类的真错误，原因留在控制台，便于排查。写明画的是人偶还是上一次的皮肤
    if (skinError !== null) console.warn(`[home] 当前账户的皮肤信息读不出来，立绘${mannequin ? "显示人偶" : "沿用上次读到的皮肤"}`, skinError);
  }, [skinError, mannequin]);

  // 出错、没有账户与账户标签三种互换时（重试成功、账户被移除）旧的原地淡出、新的淡入，各给一个 key
  const accountLine = () => {
    if (accounts.kind === "error" || retrying) {
      return (
        <span key="error" className={s.greetIssue}>
          <span className={s.greetMuted}>{BOOT_SLICE_ERROR.accounts}</span>
          <Button size="sm" variant="ghost" icon="refresh" loading={retrying} onClick={() => void run(() => actions.reload("accounts"), BOOT_SLICE_ERROR.accounts)}>
            {HOME_COPY.retry}
          </Button>
        </span>
      );
    }
    if (accounts.kind === "loading") throw new Error("账户还在加载，却要画账户行");
    if (account === null) {
      return (
        <span key="none" className={s.greetIssue}>
          <span className={s.greetMuted}>{HOME_COPY.noAccount}</span>
          <Button size="sm" variant="secondary" icon="plus" onClick={() => go({ page: "accounts" })}>
            {HOME_COPY.addAccount}
          </Button>
        </span>
      );
    }
    return (
      <Tag key="account" tone="accent" size="sm" icon={ACCOUNT_ICON[account.kind]}>
        {accountKindLabel(account.kind, account.authServer)}
      </Tag>
    );
  };

  const hello = greeting(date);
  const branch = tier === "wide" ? GREET_BRANCH_SIZE.wide : GREET_BRANCH_SIZE.compact;

  return (
    <Card span={span} padding="none" className={cx(s.rowOne, s.greet)}>
      <BlossomBranch width={branch.width} height={branch.height} mirror dim className={s.greetBranch} />
      <div ref={bodyRef} className={s.greetBody}>
        <span className={s.greetDate}>{HOME_COPY.dateLine(date)}</span>
        <h1 className={s.greetTitle}>
          <span className={s.greetHello}>
            {hello}
            {/* 逗号跟着名字来去：之后才到的名字与它一起淡入，挂载时就在的不另播 */}
            <AnimatePresence>
              {shown !== null && (
                <motion.span
                  key="comma"
                  initial={mounted.current ? { opacity: 0 } : false}
                  animate={{ opacity: 1, transition: fade.in }}
                  exit={{ opacity: 0, transition: fade.out }}
                >
                  {HOME_COPY.greetingComma}
                </motion.span>
              )}
            </AnimatePresence>
          </span>
          <Loadable
            view={accountGate.view}
            skeleton={
              <span className={s.greetName}>
                <Skeleton shape="block" width="70%" height={SKELETON_SIZE.greetName} radius="sm" />
              </span>
            }
          >
            {() => <Appear>{shown !== null && <span key="name" className={s.greetName}>{shown.name}</span>}</Appear>}
          </Loadable>
        </h1>
        <Loadable
          view={accountGate.view}
          skeleton={
            <span className={s.greetLine}>
              <Skeleton shape="block" width="40%" height={SKELETON_SIZE.tagSm} radius="pill" />
            </span>
          }
          className={s.greetAccount}
        >
          {() => <Appear itemClassName={s.greetLine}>{accountLine()}</Appear>}
        </Loadable>
      </div>

      <div className={cx(s.greetFoot, shown !== null && s.greetFootFigure)}>
        {/* 下载开始时这一行淡入、全部结束时淡出；底栏贴底，下面的统计与花期不动 */}
        <Appear>
          {downloadsTitle !== null && taskProgress !== null && (
            <List key="downloads">
              <ListRow
                size="lg"
                leading={<Icon name="download" size={18} />}
                title={downloadsTitle}
                progress={<ProgressBar value={taskProgress} tone={stalled ? "warn" : "info"} size="sm" label={HOME_COPY.downloadsProgress} />}
                onClick={() => go({ page: "tasks" })}
              />
            </List>
          )}
        </Appear>
        {/* 游玩记录读取失败时日历原位报错并给重试，这里不重复报错：统计与近 7 天花期整块淡出，重试时随加载区回来 */}
        <Appear>
          {play.status !== "error" && (
            <div key="stats" className={s.greetCareer}>
              <div className={s.greetStats}>
                <Loadable view={instances.view} skeleton={<GreetingStatSkeleton />}>
                  {() => (
                    <Appear>
                      {instances.failed ? (
                        <span key="failed" className={s.greetStat}>
                          <b className={s.greetStatValue}>{HOME_COPY.totalUnknown}</b>
                          <span className={s.ellipsis}>{BOOT_SLICE_ERROR.instances}</span>
                        </span>
                      ) : (
                        <TotalCareerStat key="listed" list={list} />
                      )}
                    </Appear>
                  )}
                </Loadable>
                <Loadable view={play.status === "loading" ? play.gate.view : "content"} skeleton={<GreetingStatSkeleton />}>
                  {() => {
                    if (play.status === "loading") throw new Error("游玩记录还在加载，却要画问候卡的数字");
                    return <RhythmStat activity={play.activity} instances={instances} list={list} />;
                  }}
                </Loadable>
              </div>
              <WeekBloom activity={play.status === "ready" ? play.activity : null} today={today} selected={selected} onPickDay={onPickDay} />
            </div>
          )}
        </Appear>
      </div>

      {/* 立绘随账户一起到：之后才出现的淡入并从略小处落到位；包裹层负责定位，入场的缩放不改变按钮的落点 */}
      <Appear itemClassName={s.figureSlot}>
        {shown !== null && (
          <Tooltip key="figure" content={HOME_COPY.manageAccount} sub={accountKindLabel(shown.kind, shown.authServer)} side="left">
            <button type="button" className={s.figureButton} aria-label={HOME_COPY.manageAccount} onClick={() => go({ page: "accounts" })}>
              <PetalGround className={s.figureGround} />
              <AccountFigure uuid={shown.uuid} skin={figure} scale={tier === "compact" ? 5 : 6} interactive className={s.figure} />
            </button>
          </Tooltip>
        )}
      </Appear>
    </Card>
  );
}

/** 活动任务按下载行的口径分开数（见 copy.ts 的 downloadsLine）。 */
function downloadCounts(tasks: readonly Task[]): DownloadCounts {
  const running = tasks.filter((t) => t.status === "running");
  return {
    downloading: running.filter((t) => DOWNLOADS_WHEN_RUNNING[t.kind]).length,
    local: running.filter((t) => !DOWNLOADS_WHEN_RUNNING[t.kind]).length,
    paused: tasks.filter((t) => t.status === "paused").length,
    queued: tasks.filter((t) => t.status === "queued").length,
  };
}

/** 单个统计项的骨架：照真实的数值行与说明行画，行高相同。 */
function GreetingStatSkeleton() {
  return (
    <span className={cx(s.greetStat, s.greetStatSkeleton)}>
      <span className={s.greetStatValue}>
        <Skeleton shape="text" width="75%" />
      </span>
      <Skeleton shape="text" width="60%" />
    </span>
  );
}

function TotalCareerStat({ list }: { list: readonly InstanceSummary[] }) {
  const hours = totalPlaytime(list);
  return (
    <span className={s.greetStat}>
      <b className={s.greetStatValue}>{hours === null ? HOME_COPY.totalUnknown : HOME_COPY.totalHours(hours)}</b>
      <span className={s.ellipsis}>{HOME_COPY.totalPlayed}</span>
    </span>
  );
}

/**
 * 第二格节奏指标：今天已游玩写今日时长（连续满 2 天时附连续天数），格子窄时两行各换成短写；今天还没玩但昨天接得上连续天数时写连续天数；
 * 其余情况若近 30 天有常玩加载器则展示常玩加载器，避免打开启动器首屏先摆出「尚未开始 + 0 天」两项零值。
 */
function RhythmStat({ activity, instances, list }: { activity: PlayActivity; instances: InstancesView; list: readonly InstanceSummary[] }) {
  const today = minutesOn(activity, activity.today);
  const streak = streakDays(activity);
  // 这一局的时长要等结束才入账，运行期间不说今天尚未开始
  const playing = useLauncherSelector((s) => activeSessions(s).some((session) => session.phase === "running"));
  if (today > 0) {
    const hours = shortHours(today);
    return (
      <span className={s.greetStat}>
        <b className={s.greetStatValue}>
          <FitText full={formatPlaytime(today)} short={hours === null ? formatPlaytime(today) : HOME_COPY.totalHours(hours)} />
        </b>
        <span className={s.ellipsis}>
          {streak > 1 ? <FitText full={HOME_COPY.todayStreak(streak)} short={HOME_COPY.todayStreakShort(streak)} /> : HOME_COPY.today}
        </span>
      </span>
    );
  }
  if (streak > 0) {
    return (
      <span className={s.greetStat}>
        <b className={s.greetStatValue}>{HOME_COPY.days(streak)}</b>
        <span className={s.ellipsis}>{HOME_COPY.streak}</span>
      </span>
    );
  }
  if (instances.view === "content" && !instances.failed) {
    const top = topLoader(activity, list);
    if (top !== null) {
      return (
        <span className={s.greetStat}>
          <b className={s.greetStatValue}>{LOADER_NAME[top.loader]}</b>
          <span className={s.ellipsis}>{HOME_COPY.topLoader}</span>
        </span>
      );
    }
  }
  return (
    <span className={s.greetStat}>
      <b className={s.greetStatValue}>{playing ? HOME_COPY.playing : HOME_COPY.todayNone}</b>
      <span className={s.ellipsis}>{HOME_COPY.today}</span>
    </span>
  );
}
