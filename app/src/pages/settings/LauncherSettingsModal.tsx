// 设置页「游戏目录」卡里读取其他启动器版本设置的入口与弹窗：列出当前游戏目录里各实例在其他启动器中单独保存的版本设置，
// 逐个实例写明将写入、保留与不迁移的项，读不出的文件单列；确认后只提交有改动的实例。
// 这里列的只是预览：写入时后端按此刻的盘面逐个重算，只改仍是默认值的项。

import { useState } from "react";
import { FOREIGN_ACTION_ERROR } from "../../copy/flows";
import { useLoadingGate } from "../../lib/loading-gate";
import { cx } from "../../lib/util";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import {
  useLauncherSettingsPreview,
  type LauncherSettingsEntryDto,
  type LauncherSettingsPreviewDto,
  type MappedSettingsDto,
  type SettingField,
} from "../../state/queries/foreign";
import { invalidate } from "../../state/resource";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { LAUNCHER_SETTINGS_COPY as COPY, SETTING_FIELD_LABEL, SETTINGS_SOURCE_LABEL, settingValue } from "./launcher-settings-copy";
import css from "./launcher-settings.module.css";

/** 预览的查询 key（见 state/queries/foreign 的 useLauncherSettingsPreview）。 */
const PREVIEW_KEY = "foreign:launcher-settings";

/** 各项的列出顺序，与说明里的顺序一致。 */
const FIELD_ORDER: readonly SettingField[] = ["isolation", "memory_mb", "java", "jvm_args", "resolution", "fullscreen", "description"];

/** 取值是路径或参数的项，按等宽字体显示。 */
const MONO_FIELDS: ReadonlySet<SettingField> = new Set(["java", "jvm_args"]);

/** 这份映射里将写入的项，按列出顺序。 */
export function changedFields(mapped: MappedSettingsDto): SettingField[] {
  return FIELD_ORDER.filter((field) => mapped[field] !== null);
}

/** 有改动、要提交写入的实例，按预览里的顺序。 */
export function pendingIds(preview: LauncherSettingsPreviewDto): string[] {
  return preview.entries.filter((entry) => changedFields(entry.changes).length > 0).map((entry) => entry.id);
}

/** 当前目录行之下的入口：按钮与它打开的弹窗。 */
export function LauncherSettingsEntry() {
  const [open, setOpen] = useState(false);
  const show = () => {
    // 关着时预览没人订阅，失效即丢弃，打开后按此刻的游戏目录重新读取。不丢的话，切换游戏目录或在实例页改过设置后
    // 再打开，列的还是上一次读到的实例与取值
    invalidate(PREVIEW_KEY);
    setOpen(true);
  };
  return (
    <div className={css.entry}>
      <Button size="sm" icon="sliders" onClick={show}>
        {COPY.entry}
      </Button>
      <LauncherSettingsModal open={open} onClose={() => setOpen(false)} />
    </div>
  );
}

export interface LauncherSettingsModalProps {
  open: boolean;
  onClose(): void;
}

export function LauncherSettingsModal({ open, onClose }: LauncherSettingsModalProps) {
  const preview = useLauncherSettingsPreview(open);
  const actions = useLauncherActions();
  const run = useRunner();
  // 读得快时不闪骨架；骨架一旦出现至少停留一会儿，与列表交叉淡化
  const gate = useLoadingGate(preview.status === "loading");
  const [submitting, setSubmitting] = useState(false);

  const settled = gate.view === "content";
  const data = settled && preview.status === "ready" ? preview.data : null;
  const failed = settled && preview.status === "error" ? preview.error : null;
  const ids = data === null ? [] : pendingIds(data);
  // 写入键常驻：读取中、读取失败、没有要写的时带原因禁用，不在读到后才插进底栏把「取消」挤开
  const submitReason = data === null ? (failed === null ? COPY.reading : describeError(failed)) : ids.length === 0 ? COPY.nothingToWrite : undefined;

  const submit = async () => {
    setSubmitting(true);
    const result = await run(() => actions.applyLauncherSettings(ids), FOREIGN_ACTION_ERROR.applySettings);
    setSubmitting(false);
    // 失败时通知里是后端原文，弹窗留着，可改正后重试
    if (!result.ok) return;
    actions.toast("success", COPY.applied(result.value.length));
    onClose();
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={COPY.entry}
      icon="sliders"
      subtitle={data !== null ? data.game_dir : failed !== null ? undefined : null}
      size="md"
      layoutKey={`${gate.view}:${preview.status}`}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {COPY.cancel}
          </Button>
          <Button variant="primary" loading={submitting} disabledReason={submitReason} onClick={() => void submit()}>
            {COPY.submit}
          </Button>
        </>
      }
    >
      <div className={css.body}>
        <p className={css.intro}>{COPY.intro}</p>
        <Loadable view={gate.view} skeleton={<PreviewSkeleton />} busyLabel={COPY.reading}>
          {() => {
            if (preview.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button variant="ghost" size="sm" onClick={preview.reload}>
                      {COPY.retry}
                    </Button>
                  }
                >
                  <span className={css.calloutTitle}>{FOREIGN_ACTION_ERROR.readSettings}</span>
                  <span className={css.errorText}>{describeError(preview.error)}</span>
                </Callout>
              );
            }
            if (preview.status !== "ready") throw new Error("版本设置预览尚未读到，不能列出");
            return <PreviewList preview={preview.data} />;
          }}
        </Loadable>
      </div>
    </Modal>
  );
}

function PreviewSkeleton() {
  return (
    <div>
      {[0, 1].map((i) => (
        <div key={i} className={css.skeletonRow}>
          <Skeleton shape="text" width="40%" />
          <Skeleton shape="text" lines={2} />
        </div>
      ))}
    </div>
  );
}

function PreviewList({ preview }: { preview: LauncherSettingsPreviewDto }) {
  if (preview.entries.length === 0 && preview.broken.length === 0) {
    return <EmptyState compact icon="sliders" title={COPY.emptyTitle} body={COPY.emptyBody} />;
  }
  return (
    <ul className={css.list} aria-label={COPY.listLabel}>
      {preview.entries.map((entry) => (
        <EntryRow key={`entry:${entry.id}`} entry={entry} />
      ))}
      {preview.broken.map((broken) => (
        <li key={`broken:${broken.id}`} className={css.row}>
          <div className={css.rowHead}>
            <span className={css.name}>{broken.id}</span>
            <Tag size="sm" tone="danger">
              {COPY.unreadable}
            </Tag>
          </div>
          <span className={css.path}>{broken.path}</span>
          <span className={css.reason}>{broken.reason}</span>
        </li>
      ))}
    </ul>
  );
}

function EntryRow({ entry }: { entry: LauncherSettingsEntryDto }) {
  const changes = changedFields(entry.changes);
  const kept = FIELD_ORDER.filter((field) => entry.kept.includes(field));
  const ignored = entry.changes.ignored;
  return (
    <li className={css.row}>
      <div className={css.rowHead}>
        <span className={css.name}>{entry.id}</span>
        <Tag size="sm">{SETTINGS_SOURCE_LABEL[entry.source]}</Tag>
        <span className={css.status}>{changes.length === 0 ? COPY.upToDate : COPY.writes(changes.length)}</span>
      </div>
      {changes.length > 0 && (
        <dl className={css.changes}>
          {changes.map((field) => (
            <div key={field} className={css.change}>
              <dt className={css.changeKey}>{SETTING_FIELD_LABEL[field]}</dt>
              <dd className={cx(css.changeValue, MONO_FIELDS.has(field) && css.mono)}>{settingValue(field, entry.changes)}</dd>
            </div>
          ))}
        </dl>
      )}
      {kept.length > 0 && <p className={css.note}>{COPY.kept(kept.map((field) => SETTING_FIELD_LABEL[field]))}</p>}
      {ignored.length > 0 && (
        <div className={css.ignored}>
          <span>{COPY.ignoredTitle}</span>
          <ul className={css.ignoredList}>
            {ignored.map((item, i) => (
              <li key={`${i}:${item.key}`}>{COPY.ignoredItem(item.key, item.reason)}</li>
            ))}
          </ul>
        </div>
      )}
    </li>
  );
}
