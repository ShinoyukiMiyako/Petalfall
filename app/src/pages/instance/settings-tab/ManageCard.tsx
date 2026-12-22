import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ACTION_ERROR, lockReason, MODPACK_REIMPORT_COPY, REINSTALL_LOADER_LABEL, TOAST_COPY } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { canReinstallLoader, needsReimport } from "../../../domain/rules";
import { useLoadingGate, type LoadingView } from "../../../lib/loading-gate";
import { cx } from "../../../lib/util";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { describeError } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector, useNow } from "../../../state/launcher";
import { useTemplateInfo } from "../../../state/queries/starter";
import { reimportRoute } from "../../../state/route";
import { canPinMore } from "../../../state/selectors";
import { Button } from "../../../ui/Button";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { Loadable } from "../../../ui/Loadable";
import { SettingRow } from "../../../ui/SettingRow";
import { Skeleton } from "../../../ui/Skeleton";
import { TextInput } from "../../../ui/TextInput";
import { Toggle } from "../../../ui/Toggle";
import { NoteSlot } from "../../shared/NoteSlot";
import { SETTINGS_COPY } from "../copy";
import styles from "../instance.module.css";
import { MANAGE_COPY } from "../manage-copy";
import { deletableWorldCount, instanceFolderPath } from "../model";
import type { InstanceOps } from "../ops";
import { SMALL_CONTROL_HEIGHT, type SettingsEditor } from "./SettingsLayout";
import { useManageActions } from "./useManageActions";

// ---------------------------------------------------------------- 实例管理

interface ManageCardProps {
  inst: InstanceSummary;
  ops: InstanceOps;
  editor: SettingsEditor | null;
  view: LoadingView;
}

export function ManageCard({ inst, ops, editor, view }: ManageCardProps) {
  const { share, restore, upgrade, revert, dialogs } = useManageActions(inst, ops);
  const pinBlocked = useLauncherSelector((s) => !inst.pinned && !canPinMore(s));
  const gameDir = useLauncherSelector((s) => (s.settings === null ? null : s.settings.gameDir));
  const { tier } = useShell();
  const { go } = useNav();
  const [name, setName] = useState(inst.name);
  const [renaming, setRenaming] = useState(false);
  // 头图那边也能改名：名字从外部变了就跟着同步
  useEffect(() => setName(inst.name), [inst.name]);
  const changed = name.trim() !== inst.name;
  const error = changed ? ops.nameError(name) : null;
  const hint = changed ? ops.nameNote(name) : null;
  const nameNote = error !== null ? error : hint !== null ? hint : SETTINGS_COPY.nameNote;
  const renameReason = lockReason(ops.locks.rename, "rename");
  const repairReason = ops.repairReason;
  const deleteReason = lockReason(ops.locks.delete, "delete");
  const folder = gameDir === null ? null : instanceFolderPath(gameDir, inst.id);
  // 补全修不好时说明直接写后端给的原因，不再说补全会做什么；它也进候选一起占位
  const unrepairable = inst.unrepairableReason;
  const repairNote = unrepairable !== null ? unrepairable : ops.locks.repair === "running" ? SETTINGS_COPY.repairRunning : SETTINGS_COPY.repairNote;
  const repairNotes = unrepairable === null ? [SETTINGS_COPY.repairNote, SETTINGS_COPY.repairRunning] : [SETTINGS_COPY.repairNote, SETTINGS_COPY.repairRunning, unrepairable];

  const saveName = () => {
    if (!changed || error !== null || renaming) return;
    setRenaming(true);
    void ops.rename(name).then(() => setRenaming(false));
  };

  return (
    <Card padding="lg" className={styles.settingsWide}>
      <CardHeader icon="box" title={SETTINGS_COPY.manageTitle} />
      <div>
        {/* 校验错误与提示换进说明位：说明槽常驻原来的说明占位，格高取它与当前这条里高的那条（现有的错误与提示都比它短），
            出错、改对时这一行不变高，下面的行与危险区不跳 */}
        <SettingRow
          title={SETTINGS_COPY.nameTitle}
          description={
            <NoteSlot
              current={nameNote}
              options={[SETTINGS_COPY.nameNote, nameNote]}
              tone={error === null ? undefined : "danger"}
            />
          }
        >
          <TextInput
            value={name}
            onChange={setName}
            size="sm"
            maxLength={32}
            invalid={error !== null}
            disabled={renameReason !== undefined}
            aria-label={SETTINGS_COPY.nameTitle}
            onEnter={saveName}
            className={styles.nameInput}
          />
          {/* 锁住时改用带原因的禁用（悬停说明为什么），否则名字没改时的普通禁用会把原因吞掉 */}
          <Button size="sm" disabled={renameReason === undefined && (!changed || error !== null)} disabledReason={renameReason} loading={renaming} onClick={saveName}>
            {SETTINGS_COPY.rename}
          </Button>
        </SettingRow>
        <DescriptionRow key={inst.id} editor={editor} view={view} />
        <SettingRow title={SETTINGS_COPY.pinTitle} description={SETTINGS_COPY.pinNote}>
          <Toggle checked={inst.pinned} onChange={ops.togglePin} ariaLabel={SETTINGS_COPY.pinTitle} disabledReason={pinBlocked ? TOAST_COPY.pinLimit : undefined} />
        </SettingRow>
        <SettingRow title={SETTINGS_COPY.folderTitle} description={folder === null ? undefined : <code className={styles.path}>{folder}</code>}>
          <Button size="sm" icon="folder" disabledReason={ops.folderReason("instance")} onClick={() => ops.openFolder("instance")}>
            {SETTINGS_COPY.open}
          </Button>
        </SettingRow>
        <TemplateRow id={inst.id} locked={ops.settingsReason} />
        <SettingRow title={MANAGE_COPY.shareTitle}>
          <span className={styles.historyActions}>
            <HistoryButton action={restore} label={MANAGE_COPY.restore} />
            <Button size="sm" disabledReason={share.disabledReason} onClick={share.onSelect}>
              {MANAGE_COPY.share}
            </Button>
          </span>
        </SettingRow>
        <SettingRow title={MANAGE_COPY.upgradeTitle}>
          <span className={styles.historyActions}>
            <HistoryButton action={revert} label={MANAGE_COPY.revert} />
            <Button size="sm" icon="arrow-up" disabledReason={upgrade.disabledReason} onClick={upgrade.onSelect}>
              {MANAGE_COPY.upgrade}
            </Button>
          </span>
        </SettingRow>
        {needsReimport(inst) ? (
          <SettingRow title={MODPACK_REIMPORT_COPY.menuReimport} description={MODPACK_REIMPORT_COPY.note}>
            <Button size="sm" icon="modpack" onClick={() => go(reimportRoute(inst))}>
              {MODPACK_REIMPORT_COPY.reimport}
            </Button>
          </SettingRow>
        ) : (
          <>
            {/* 游戏启动、退出时说明在两条之间换：说明槽按长的那条占位，这一行与下面的行不跟着变高变矮 */}
            <SettingRow
              title={SETTINGS_COPY.repairTitle}
              description={<NoteSlot current={repairNote} options={repairNotes} />}
            >
              <Button size="sm" icon="wrench" disabled={ops.locks.repair === "installing"} focusableWhenDisabled disabledReason={ops.locks.repair === "installing" ? undefined : repairReason} onClick={ops.repair}>
                <SwapLabel busy={ops.locks.repair === "installing"} idle={SETTINGS_COPY.repair} />
              </Button>
            </SettingRow>
            {/* 与补全同一个任务、同一把锁：哪个按钮点的都一样，进行中时两行都写「进行中」 */}
            {canReinstallLoader(inst) && (
              <SettingRow
                title={REINSTALL_LOADER_LABEL}
                description={
                  <NoteSlot
                    current={ops.locks.repair === "running" ? SETTINGS_COPY.reinstallLoaderRunning : SETTINGS_COPY.reinstallLoaderNote}
                    options={[SETTINGS_COPY.reinstallLoaderNote, SETTINGS_COPY.reinstallLoaderRunning]}
                  />
                }
              >
                <Button
                  size="sm"
                  icon="wrench"
                  disabled={ops.locks.repair === "installing"}
                  focusableWhenDisabled
                  disabledReason={ops.locks.repair === "installing" ? undefined : lockReason(ops.locks.repair, "reinstallLoader")}
                  onClick={ops.reinstallLoader}
                >
                  <SwapLabel busy={ops.locks.repair === "installing"} idle={SETTINGS_COPY.reinstallLoader} />
                </Button>
              </SettingRow>
            )}
          </>
        )}
      </div>
      <div className={styles.dangerZone} data-stack={tier === "compact" || undefined}>
        <div className={styles.dangerText}>
          <strong>{SETTINGS_COPY.deleteTitle}</strong>
          <DeleteNote inst={inst} busy={ops.busy} />
        </div>
        <Button variant="danger" icon="trash" disabledReason={deleteReason} onClick={ops.remove}>
          {SETTINGS_COPY.deleteTitle}
        </Button>
      </div>
      {dialogs}
    </Card>
  );
}

function DescriptionRow({ editor, view }: Pick<ManageCardProps, "editor" | "view">) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const current = editor === null || editor.value.description === null ? "" : editor.value.description;
  const value = draft === null ? current : draft;
  const trimmed = value.trim();
  const changed = trimmed !== current.trim();
  const save = () => {
    if (editor === null || editor.locked !== undefined || !changed || saving) return;
    setSaving(true);
    // 清空介绍时后端只接受 null。失败时保留草稿，方便直接重试。
    void editor.save({ description: trimmed === "" ? null : trimmed }).then((ok) => {
      if (ok) setDraft(null);
      setSaving(false);
    });
  };

  return (
    <SettingRow title={MANAGE_COPY.description}>
      <Loadable view={view} className={styles.nameInput} skeleton={<Skeleton shape="block" width="100%" height={SMALL_CONTROL_HEIGHT} radius="sm" />}>
        {() => (
          <TextInput
            size="sm"
            aria-label={MANAGE_COPY.description}
            placeholder={MANAGE_COPY.placeholder}
            value={value}
            onChange={setDraft}
            onEnter={save}
            disabled={editor?.locked !== undefined}
            readOnly={saving}
          />
        )}
      </Loadable>
      <Button size="sm" disabled={editor?.locked === undefined && (!changed || view !== "content")} disabledReason={editor?.locked} loading={saving} onClick={save}>
        {MANAGE_COPY.save}
      </Button>
    </SettingRow>
  );
}

/** 与默认设置的清除按钮一样预留宽度，读到备份或升级记录时标题不会重新折行。 */
function HistoryButton({ action, label }: { action: ReturnType<typeof useManageActions>["restore"]; label: string }) {
  return (
    <span className={styles.clearSlot} data-hidden={action === null || undefined} inert={action === null}>
      <Button size="sm" variant="ghost" disabled={action === null} disabledReason={action?.disabledReason} onClick={action?.onSelect}>
        {label}
      </Button>
    </span>
  );
}

/**
 * 补全、重装加载器按钮的文案：空闲时写动作，任务进行中写「进行中」。另一条画在伪元素里占宽，
 * 换字时按钮不变宽、右对齐的左缘不动，说明列也不跟着伸缩。备用文案不进文本内容与可访问名称，读屏只读当前这条。
 */
function SwapLabel({ busy, idle }: { busy: boolean; idle: string }) {
  return (
    <span className={styles.swapLabel} data-reserve={busy ? idle : SETTINGS_COPY.repairing}>
      {busy ? SETTINGS_COPY.repairing : idle}
    </span>
  );
}

/** 文本骨架的宽度：默认设置读到之前，第二行先占一行的位置。 */
const TEMPLATE_SKELETON_WIDTH = 200;

/**
 * 「设为新实例的默认设置」：保存读的是磁盘上的文件，所以游戏运行中也能存（游戏退出时才写入的改动不在其中）；
 * 只在安装、补全、改名、删除、移到别的游戏目录挪动实例目录时禁用，原因与改实例设置的锁同一套。清除与本实例无关，不受这把锁约束。
 */
function TemplateRow({ id, locked }: { id: string; locked: string | undefined }) {
  const template = useTemplateInfo();
  const actions = useLauncherActions();
  const run = useRunner();
  const now = useNow(60_000);
  const [busy, setBusy] = useState<"save" | "clear" | null>(null);
  const info = template.status === "ready" ? template.data : null;
  const present = info !== null && info.present;
  // 第二行与整页同一套出现时机：300 ms 内读到就不出骨架，骨架出现后至少停留 300 ms
  const gate = useLoadingGate(template.status === "loading");

  // 默认设置没了，「清除」淡出并变得不可交互：焦点还在它身上（浏览器随后会把它挪回 body）或已经掉回 body，
  // 键盘用户都得从文档开头重新找起。交给同一行的「保存为默认」；焦点已经在别处时不抢
  const saveRef = useRef<HTMLButtonElement>(null);
  const clearSlot = useRef<HTMLSpanElement>(null);
  const hadClear = useRef(present);
  useLayoutEffect(() => {
    const removed = hadClear.current && !present;
    hadClear.current = present;
    if (!removed) return;
    if (clearSlot.current === null || saveRef.current === null) throw new Error("「清除」与「保存为默认」尚未挂载");
    const active = document.activeElement;
    if (active !== document.body && !clearSlot.current.contains(active)) return;
    saveRef.current.focus();
  }, [present]);

  const save = () => {
    setBusy("save");
    void run(() => actions.saveInstanceAsTemplate(id), ACTION_ERROR.saveTemplate).then(() => setBusy(null));
  };
  const clear = () => {
    setBusy("clear");
    void run(() => actions.clearTemplate(), ACTION_ERROR.clearTemplate).then(() => setBusy(null));
  };

  return (
    <SettingRow
      title={SETTINGS_COPY.templateTitle}
      description={
        <span className={styles.resolutionNote}>
          <span>{SETTINGS_COPY.templateNote}</span>
          {/* 第二行常驻一行高：读取中、没存过默认设置、存过、沿用已关闭都同高，读完不塌掉一行，存下、清除时也不跳。
              配置里关了沿用排在最前，与后端套用时先看开关、再看有没有文件的顺序一致 */}
          <Loadable view={gate.view} skeleton={<Skeleton shape="text" width={TEMPLATE_SKELETON_WIDTH} />} className={styles.templateLine}>
            {() => {
              if (template.status === "error") return <span className={styles.soft}>{SETTINGS_COPY.templateError(describeError(template.error))}</span>;
              if (info === null) throw new Error("默认设置一行：加载门放行且没报错时默认设置必定已读到");
              if (!info.enabled) return <span className={styles.soft}>{SETTINGS_COPY.templateDisabled}</span>;
              if (!info.present) return <span className={styles.soft}>{SETTINGS_COPY.templateAbsent}</span>;
              if (info.source_instance === null) return <span className={styles.soft}>{SETTINGS_COPY.templateUnknownSource}</span>;
              return <TemplateSource source={info.source_instance} savedAt={info.saved_at} now={now} />;
            }}
          </Loadable>
        </span>
      }
    >
      {/* 「清除」常驻占位：默认设置读到、存下、清除时控件区不变宽，说明列不重新折行，这一行与下面的行不跳。
          没有默认设置时淡出，带 inert：点不到、聚焦不到，读屏也不读它 */}
      <span ref={clearSlot} className={styles.clearSlot} data-hidden={!present || undefined} inert={!present}>
        <Button size="sm" variant="ghost" loading={busy === "clear"} disabled={busy !== null} focusableWhenDisabled onClick={clear}>
          {SETTINGS_COPY.templateClear}
        </Button>
      </span>
      <Button ref={saveRef} size="sm" loading={busy === "save"} disabled={busy !== null && locked === undefined} focusableWhenDisabled disabledReason={locked} onClick={save}>
        {SETTINGS_COPY.templateSave}
      </Button>
    </SettingRow>
  );
}

/** 默认设置取自哪个实例的那一句：整句一行排开，窄列里只截实例名，悬停看全名。 */
function TemplateSource({ source, savedAt, now }: { source: string; savedAt: number | null; now: number }) {
  const { before, after } = SETTINGS_COPY.templateSource(savedAt, now);
  return (
    <span className={cx(styles.soft, styles.templateSource)}>
      <span>{before}</span>
      <span className={styles.ellipsis} title={source}>
        {source}
      </span>
      <span>{after}</span>
    </span>
  );
}

function DeleteNote({ inst, busy }: { inst: InstanceSummary; busy: boolean }) {
  const worlds = deletableWorldCount(inst);
  const base = worlds === null ? null : worlds > 0 ? SETTINGS_COPY.deleteWorlds(worlds) : SETTINGS_COPY.deleteNoWorlds;
  // 游戏运行中在后面追加一句：说明槽按追加之后的那条占位，游戏启动、退出时危险区不因多出一行而变高
  const running = base === null ? SETTINGS_COPY.deleteRunning : SETTINGS_COPY.deleteNoteRunning(base);
  // 存档数读不出（实例损坏、设置或工作目录读不出，都是要等用户处理的持久状态，不是加载中）时没运行就没有说明，
  // 仍按运行中那条占位：危险区标题下常驻一行空白，换来游戏启动、退出时危险区不变高。按 null 不占位会在启动的那一刻撑高一行。
  // 目录恢复、存档数从读不出变成读得出的那一下，候选从一条换成两条，行数可能变一次；这种恢复很少见，不另做处理
  return (
    <span className={styles.soft}>
      <NoteSlot current={busy ? running : base} options={base === null ? [running] : [base, running]} />
    </span>
  );
}
