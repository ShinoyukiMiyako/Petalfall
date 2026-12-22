import { AnimatePresence, motion, useIsPresent } from "framer-motion";
import { useState, type ReactNode, type Ref } from "react";
import type { WorldBackup } from "../../../domain/adapt";
import { COPY_FEEDBACK_MS } from "../../../domain/limits";
import { samePath } from "../../../domain/paths";
import { autoBackupOutcome } from "../../../domain/rules";
import { useReflow } from "../../../lib/reflow";
import { useInsertItem } from "../../../lib/useInsertItem";
import { useMounted } from "../../../lib/useMounted";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { ACTION_ERROR, gameDirSwitchReason, GAME_DIR_SWITCH_COPY } from "../../../copy/flows";
import { errorText } from "../../../state/errors";
import { openWorldBackupsDir } from "../../../state/queries/global-backups";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useDiscoveredGameDirectories, useGameDirectories, type GameDirectoryDto } from "../../../state/queries/catalog";
import { invalidate } from "../../../state/resource";
import { gameDirInUse } from "../../../state/selectors";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { IconButton } from "../../../ui/IconButton";
import { CopyButton } from "../../../ui/KV";
import { Select } from "../../../ui/Select";
import { SettingRow } from "../../../ui/SettingRow";
import { Tag } from "../../../ui/Tag";
import { Toggle } from "../../../ui/Toggle";
import { Tooltip } from "../../../ui/Tooltip";
import { useSwitchDirectory } from "../../shared/useSwitchDirectory";
import { useSettingsCommands } from "../commands";
import { GLOBAL_BACKUPS_COPY as backups, AUTO_BACKUP_SKIPPED_NOTE, GAME_DIR_COPY, KEEP_PER_WORLD_OPTIONS, LOAD_COPY, MAX_TOTAL_GB_OPTIONS, WORLD_BACKUP_COPY } from "../copy";
import { unrecorded } from "../game-model";
import { LauncherSettingsEntry } from "../LauncherSettingsModal";
import { useLoadedSettings } from "../SettingsGate";
import { useSettingWrite } from "../write";
import s from "../settings.module.css";
import { DiskUsageCard } from "./DiskUsage";
import { HiddenVersionsCard } from "./HiddenVersions";
import { ReasonHost } from "./Game";
import { GlobalBackupsModal } from "./GlobalBackupsModal";

// ---------------------------------------------------------------- 游戏目录

interface DirItemProps {
  /** popLayout 把退场的行抽出布局时要量这一层，由 AnimatePresence 递进来。 */
  ref?: Ref<HTMLLIElement>;
  /** 列表挂上之后才出现的行自己播入场；挂载时就在的跟着所在的块走。 */
  own: boolean;
  children: ReactNode;
}

function DirItem({ ref, own, children }: DirItemProps) {
  const present = useIsPresent();
  const item = useInsertItem();
  // 退场中的行留在原处淡出，按钮已经点不到、聚焦不到
  return (
    <motion.li ref={ref} className={s.dirRow} inert={!present} initial={own ? item.initial : false} animate={item.animate} exit={item.exit}>
      {children}
    </motion.li>
  );
}

/**
 * 目录列表：登记、移除一个目录后行在两个列表之间换位置。新来的行淡入落位，走掉的行原地淡出并立即让出位置，
 * 其余行滑过去。这里的行比通用列表行紧凑，所以不用 ListRow，进出场参数与它相同。
 */
function DirList<T extends { path: string }>({ items, children }: { items: readonly T[]; children: (item: T) => ReactNode }) {
  const reflow = useReflow<HTMLUListElement>();
  // 不能用 AnimatePresence 的 initial={false} 关掉首屏入场：它会让行里之后才挂载的元素也跳过入场
  const mounted = useMounted();
  return (
    <ul ref={reflow} className={s.dirList}>
      <AnimatePresence mode="popLayout">
        {items.map((item) => (
          <DirItem key={item.path} own={mounted.current}>
            {children(item)}
          </DirItem>
        ))}
      </AnimatePresence>
    </ul>
  );
}

function OtherDirectoryRow({ dir, busy }: { dir: GameDirectoryDto; busy: boolean }) {
  const run = useRunner();
  const commands = useSettingsCommands();
  const switchTo = useSwitchDirectory();
  const remove = () =>
    void run(async () => {
      await commands.removeGameDirectory(dir.path);
      invalidate("game-dirs");
    }, GAME_DIR_COPY.removeFailed);
  return (
    <>
      <span className={s.dirText}>
        <span className={s.dirName}>
          {dir.name}
          {!dir.available && (
            <Tooltip content={GAME_DIR_COPY.unavailableTip}>
              <span className={s.tagHost} tabIndex={0}>
                <Tag size="sm" tone="warn">
                  {GAME_DIR_COPY.unavailable}
                </Tag>
              </span>
            </Tooltip>
          )}
        </span>
        <span className={s.dirPath}>{dir.path}</span>
      </span>
      <Button size="sm" variant="ghost" disabledReason={gameDirSwitchReason(busy, dir.available)} onClick={() => void switchTo(dir.path, dir.name)}>
        {GAME_DIR_COPY.switch}
      </Button>
      <Button size="sm" variant="ghost" onClick={remove}>
        {GAME_DIR_COPY.remove}
      </Button>
    </>
  );
}

/**
 * 探测到、还没登记的文件夹。探测往往比已登记的目录晚回来，且多数机器上没有：不预留位置，
 * 结果到了整块淡入，下面的数据目录行与卡片滑下去。known 为 null 时已登记的目录还没读到，分不出哪些是新的，先不出。
 * 常驻挂载：块挂上时就有的结果跟着页面走，之后到的才播入场。
 */
function DiscoveredBlock({ known, current }: { known: readonly GameDirectoryDto[] | null; current: string }) {
  const discovered = useDiscoveredGameDirectories();
  const run = useRunner();
  const commands = useSettingsCommands();
  const fresh = known !== null && discovered.status === "ready" ? unrecorded(discovered.data, known, current) : [];
  return (
    <Appear>
      {known !== null && discovered.status === "error" && (
        <Callout key="discover-error" tone="danger" announce fullText>
          <span className={s.calloutTitle}>{GAME_DIR_COPY.discoverFailed}</span>
          <span className={s.errorText}>{errorText(discovered.error)}</span>
        </Callout>
      )}
      {fresh.length > 0 && (
        <div key="discovered" className={s.discovered}>
          <span className={s.subheading}>{GAME_DIR_COPY.discoveredTitle}</span>
          <DirList items={fresh}>
            {(d) => (
              <>
                <span className={s.dirText}>
                  <span className={s.dirName}>{d.name}</span>
                  <span className={s.dirPath}>{d.path}</span>
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() =>
                    void run(async () => {
                      await commands.addGameDirectory(d.name, d.path);
                      invalidate("game-dirs");
                    }, GAME_DIR_COPY.addFailed)
                  }
                >
                  {GAME_DIR_COPY.add}
                </Button>
              </>
            )}
          </DirList>
        </div>
      )}
    </Appear>
  );
}

function GameDirectoryCard() {
  const settings = useLoadedSettings();
  const busy = useLauncherSelector(gameDirInUse);
  const actions = useLauncherActions();
  const run = useRunner();
  const commands = useSettingsCommands();
  const dirs = useGameDirectories();
  const discovered = useDiscoveredGameDirectories();
  const { copyText } = useShell();
  const switchTo = useSwitchDirectory();

  const change = () =>
    void run(async () => {
      const picked = await commands.pickDirectory(settings.gameDir);
      if (picked === null || samePath(picked, settings.gameDir)) return;
      await switchTo(picked);
    }, GAME_DIR_COPY.pickFailed);

  const others = dirs.status === "ready" ? dirs.data.filter((d) => !d.is_current && !samePath(d.path, settings.gameDir)) : [];
  // 其他文件夹的个数由本机决定、多数为 0：不放推测高度的骨架（读完多半要塌掉），列表与探测结果各自到了再淡入，
  // 子区与数据目录行经让位滑开。首次探测期间「重新探测」照样转圈，看得出还在找
  const stack = useReflow<HTMLDivElement>();
  const subsection = useReflow<HTMLDivElement>();

  return (
    <Card>
      <CardHeader title={GAME_DIR_COPY.title} subtitle={GAME_DIR_COPY.subtitle} icon="folder" />
      <div ref={stack} className={s.slideStack}>
        <div className={s.pathRow}>
          <span className={s.pathBox} title={settings.gameDir}>
            {settings.gameDir}
          </span>
          <CopyButton text={settings.gameDir} label={GAME_DIR_COPY.copyPath} onCopy={copyText} feedbackMs={COPY_FEEDBACK_MS} />
          <IconButton
            icon="folder"
            variant="secondary"
            label={GAME_DIR_COPY.openFolder}
            onClick={() => void run(() => actions.openFolder("game_dir"), ACTION_ERROR.openFolder)}
          />
          <Button icon="edit" disabledReason={busy ? GAME_DIR_SWITCH_COPY.busyReason : undefined} onClick={change}>
            {GAME_DIR_COPY.change}
          </Button>
        </div>
        <LauncherSettingsEntry />

        <div ref={subsection} className={s.subsection}>
          <div className={s.subsectionHead}>
            <span className={s.subsectionText}>
              <span className={s.subheading}>{GAME_DIR_COPY.othersTitle}</span>
              <span className={s.mutedText}>{GAME_DIR_COPY.othersDesc}</span>
            </span>
            <Button size="sm" icon="refresh" loading={discovered.status === "loading" || discovered.refreshing} onClick={() => discovered.reload()}>
              {GAME_DIR_COPY.rediscover}
            </Button>
          </div>
          <Appear>
            {dirs.status === "error" && (
              <Callout
                key="dirs-error"
                tone="danger"
                announce
                action={
                  <Button size="sm" variant="ghost" onClick={() => dirs.reload()}>
                    {LOAD_COPY.retry}
                  </Button>
                }
              >
                <span className={s.calloutTitle}>{GAME_DIR_COPY.dirsFailed}</span>
                <span className={s.errorText}>{errorText(dirs.error)}</span>
              </Callout>
            )}
            {others.length > 0 && (
              <DirList key="others" items={others}>
                {(d) => <OtherDirectoryRow dir={d} busy={busy} />}
              </DirList>
            )}
          </Appear>
          <DiscoveredBlock known={dirs.status === "ready" ? dirs.data : null} current={settings.gameDir} />
        </div>

        <div className={s.dataDirRow}>
          <span>{GAME_DIR_COPY.dataDir}</span>
          <span className={s.dataDirPath}>{settings.dataDir}</span>
          <IconButton
            icon="folder"
            size="sm"
            label={GAME_DIR_COPY.openFolder}
            onClick={() => void run(() => commands.openDataDirectory(), ACTION_ERROR.openFolder)}
          />
        </div>
      </div>
    </Card>
  );
}

// ---------------------------------------------------------------- 存档备份

/** 下拉的取值：常用几档，加上配置里不在其中的当前值，从小到大。 */
function countOptions(presets: readonly number[], current: number, label: (n: number) => string): { value: string; label: string }[] {
  const values = presets.includes(current) ? [...presets] : [...presets, current].sort((a, b) => a - b);
  return values.map((n) => ({ value: String(n), label: label(n) }));
}

function WorldBackupCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const c = WORLD_BACKUP_COPY;
  const run = useRunner();
  const [open, setOpen] = useState(false);
  const committed = settings.worldBackup;
  // 后端要求三项一起写：每次写入以三个控件此刻显示的值为底，连续改两项时后一次不会把前一次还没落盘的改动写回去
  let shown: WorldBackup = committed;
  const write = (patch: Partial<WorldBackup>) => actions.updateSettings({ worldBackup: { ...shown, ...patch } });
  const auto = useSettingWrite(committed.auto, c.auto, (value: boolean) => write({ auto: value }));
  const keep = useSettingWrite(committed.keepPerWorld, c.keep, (value: number) => write({ keepPerWorld: value }));
  const total = useSettingWrite(committed.maxTotalGb, c.total, (value: number) => write({ maxTotalGb: value }));
  shown = { auto: auto.value, keepPerWorld: keep.value, maxTotalGb: total.value };
  const pruneReason = auto.value ? undefined : c.pruneOff;
  // 「不会备份」那一行只在少数组合下出现，不预留：它淡入淡出，下面两行滑开
  const rows = useReflow<HTMLDivElement>();
  return (
    <Card>
      <CardHeader title={c.title} subtitle={c.subtitle} icon="archive" />
      <div ref={rows} className={s.slideStack}>
        <SettingRow
          title={c.auto}
          description={
            <>
              {c.autoDesc}
              <Appear>
                {autoBackupOutcome(settings.afterLaunch, auto.value) === "skipped" && (
                  <span key="skipped" className={s.descNote}>
                    {AUTO_BACKUP_SKIPPED_NOTE}
                  </span>
                )}
              </Appear>
            </>
          }
        >
          <Toggle checked={auto.value} onChange={auto.set} ariaLabel={c.auto} />
        </SettingRow>
        <SettingRow title={c.keep} description={c.keepDesc}>
          <ReasonHost reason={pruneReason}>
            <Select<string>
              className={s.select}
              size="sm"
              ariaLabel={c.keep}
              value={String(keep.value)}
              disabled={!auto.value}
              onChange={(value) => keep.set(Number(value))}
              options={countOptions(KEEP_PER_WORLD_OPTIONS, keep.value, c.keepOption)}
            />
          </ReasonHost>
        </SettingRow>
        <SettingRow title={c.total} description={c.totalDesc}>
          <ReasonHost reason={pruneReason}>
            <Select<string>
              className={s.select}
              size="sm"
              ariaLabel={c.total}
              value={String(total.value)}
              disabled={!auto.value}
              onChange={(value) => total.set(Number(value))}
              options={countOptions(MAX_TOTAL_GB_OPTIONS, total.value, c.totalOption)}
            />
          </ReasonHost>
        </SettingRow>
        <SettingRow stackOnCompact title={backups.title} description={backups.desc}>
          <div className={s.inlineActions}>
            <Button size="sm" icon="folder" onClick={() => void run(openWorldBackupsDir, ACTION_ERROR.openFolder)}>
              {backups.openFolder}
            </Button>
            <Button size="sm" onClick={() => setOpen(true)}>{backups.manage}</Button>
          </div>
        </SettingRow>
      </div>
      <GlobalBackupsModal open={open} onClose={() => setOpen(false)} />
    </Card>
  );
}

export function StorageSection() {
  return (
    <>
      <GameDirectoryCard />
      <HiddenVersionsCard />
      <DiskUsageCard />
      <WorldBackupCard />
    </>
  );
}
