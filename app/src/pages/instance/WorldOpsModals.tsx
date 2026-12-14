// 概览存档卡的三个弹窗：导入存档（从压缩包或文件夹）、复制存档（到本实例或别的实例）、重命名存档。导入存档也用于拖进窗口的
// 存档压缩包（见 PlaceFilesModal），这时顶上多一个实例选择。
// 都经 AnimatePresence 只在打开时挂载，每次打开从头开始：导入每次都重新读来源，勾选从默认值开始。
// 实例此刻能不能做由调用方经 lockReason 给出（与菜单项同一条），打开期间被锁时主按钮据此禁用、勾选与输入保留。

import { useState } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { gameVersionsFromManifest, type GameVersion } from "../../domain/game-versions";
import { lastSegment } from "../../domain/paths";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useManifest } from "../../state/queries/catalog";
import { useInstanceContent, type WorldDto } from "../../state/queries/instance";
import { useResource } from "../../state/resource";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Field } from "../../ui/Field";
import { Loadable } from "../../ui/Loadable";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { Select, type SelectOption } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { TextInput } from "../../ui/TextInput";
import { WarnNote } from "../../ui/WarnNote";
import { WorldPicker, type WorldPickerItem } from "../shared/world-picker/WorldPicker";
import { WORLD_OPS_COPY as COPY } from "./copy";
import { worldName } from "./model";
import styles from "./move.module.css";
import type { WorldRef } from "./WorldBackupsModal";
import { foldersCollide, levelNameError, newerWorldsWarning, sharesSaves } from "./world-ops-model";

/** 找存档的查询键前缀：每次选完来源都先让它失效，同一个文件改过之后再选不会拿到上次的结果。 */
export const IMPORTABLE_WORLDS_RESOURCE = "importable-worlds";

/** 版本清单还没读到或读不出来时没有可比的，不提醒。 */
function useGameVersions(): readonly GameVersion[] {
  const manifest = useManifest();
  return manifest.status === "ready" ? gameVersionsFromManifest(manifest.data) : [];
}

// ---------------------------------------------------------------- 导入

export interface ImportWorldsModalProps {
  inst: InstanceSummary;
  /** 对话框选定的 .zip 或文件夹（绝对路径）。 */
  source: string;
  /** 实例里已有的存档文件夹名：勾选的与之重名时提一句会加序号。 */
  existing: readonly string[];
  lockReason: string | undefined;
  /** 可以改放进哪个实例（拖进窗口的存档）：给了它，弹窗顶上多一个实例下拉，换了实例由调用方换上它的 inst、existing 与 lockReason。 */
  target?: { options: readonly SelectOption<string>[]; onChange(id: string): void };
  onClose(): void;
}

export function ImportWorldsModal({ inst, source, existing, lockReason, target, onClose }: ImportWorldsModalProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  const found = useResource(`${IMPORTABLE_WORLDS_RESOURCE}:${source}`, () => actions.findImportableWorlds(source));
  const gate = useLoadingGate(found.status === "loading");
  const versions = useGameVersions();
  // 记没勾的：读到时默认全选
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const reflow = useReflow<HTMLDivElement>();

  const worlds = gate.view === "content" && found.status === "ready" ? found.data : null;
  const items: WorldPickerItem[] = worlds === null ? [] : worlds.map((w) => ({ key: w.path, name: w.name === null ? w.folder : w.name, sizeBytes: w.size_bytes, lastPlayed: w.last_played }));
  const picked = worlds === null ? [] : worlds.filter((w) => !excluded.has(w.path));
  const named = picked.map((w) => ({ path: w.path, name: w.name === null ? w.folder : w.name }));
  const warning = newerWorldsWarning(
    versions,
    picked.map((w) => ({ name: w.name === null ? w.folder : w.name, gameVersion: w.game_version })),
    inst.mcVersion,
  );
  const collision = foldersCollide(
    picked.map((w) => w.folder),
    existing,
  );

  const submitReason =
    gate.view !== "content" || found.status === "loading"
      ? COPY.scanningReason
      : found.status === "error"
        ? COPY.scanFailedReason
        : picked.length === 0
          ? COPY.nonePicked
          : lockReason;

  const submit = async () => {
    const outcome = await run(() => actions.importWorlds(inst.id, source, named), ACTION_ERROR.importWorlds);
    if (outcome.ok) onClose();
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button variant="primary" icon="upload" disabledReason={submitReason} onClick={() => void submit()}>
        {COPY.importConfirm}
      </Button>
    </>
  );

  const layoutKey = `${gate.view}:${found.status}:${items.length}:${warning !== null}:${collision}`;

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={COPY.importTitle}
      icon="world"
      subtitle={COPY.importSource(lastSegment(source))}
      size="md"
      footer={footer}
      layoutKey={layoutKey}
    >
      <div ref={reflow} className={styles.body}>
        {target !== undefined && (
          <Field label={COPY.importTarget}>
            <Select value={inst.id} onChange={target.onChange} options={target.options} block />
          </Field>
        )}
        <Loadable view={gate.view} skeleton={<Skeleton shape="text" lines={3} />} busyLabel={COPY.scanning}>
          {() => {
            if (found.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button variant="ghost" size="sm" onClick={found.reload}>
                      {COPY.retry}
                    </Button>
                  }
                >
                  {errorText(found.error)}
                </Callout>
              );
            }
            if (worlds === null) throw new Error("加载门已放行，找存档却还没有结果");
            if (worlds.length === 1) return <p className={styles.hint}>{COPY.importOne(items[0].name, formatBytes(items[0].sizeBytes))}</p>;
            return <WorldPicker items={items} picked={new Set(picked.map((w) => w.path))} onChange={(next) => setExcluded(new Set(worlds.filter((w) => !next.has(w.path)).map((w) => w.path)))} />;
          }}
        </Loadable>
        <Appear>
          {warning !== null && <WarnNote key="newer">{warning}</WarnNote>}
          {collision && (
            <p key="collision" className={styles.hint}>
              {COPY.numberedOnCollision}
            </p>
          )}
        </Appear>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------- 复制

export interface CopyWorldsModalProps {
  inst: InstanceSummary;
  /** 本实例的存档，按存档卡的顺序。 */
  worlds: readonly WorldDto[];
  /** 从哪一行打开的：默认只勾它。 */
  initial: string;
  lockReason: string | undefined;
  onClose(): void;
}

export function CopyWorldsModal({ inst, worlds, initial, lockReason, onClose }: CopyWorldsModalProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  const instances = useLauncherSelector((s) => s.instances);
  const versions = useGameVersions();
  const [target, setTarget] = useState(inst.id);
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set([initial]));
  const reflow = useReflow<HTMLDivElement>();
  const toSelf = target === inst.id;
  const targetInst = instances.find((i) => i.id === target);
  // 目标与本实例都不隔离时复制进的是同一个存档文件夹，按复制到本实例处理，另说一句两者共用存档
  const shared = !toSelf && targetInst !== undefined && sharesSaves(inst, targetInst);
  const sameSaves = toSelf || shared;
  // 复制到别的实例时要看那边已有哪些存档：读不到时不提重名，后端照样加序号
  const targetContent = useInstanceContent(sameSaves ? null : target);
  const targetWorlds = sameSaves ? worlds : targetContent.status === "ready" ? targetContent.data.worlds : [];

  // 正在安装的实例没有可放存档的地方；本实例总在第一个
  const options: SelectOption<string>[] = [
    { value: inst.id, label: COPY.thisInstance(inst.name), hint: inst.mcVersion === null ? undefined : inst.mcVersion },
    ...instances.filter((i) => i.id !== inst.id && i.status !== "installing").map((i) => ({ value: i.id, label: i.name, hint: i.mcVersion === null ? undefined : i.mcVersion })),
  ];

  const chosen = worlds.filter((w) => picked.has(w.dir_name));
  const items: WorldPickerItem[] = worlds.map((w) => ({ key: w.dir_name, name: worldName(w), sizeBytes: w.size_bytes, lastPlayed: w.last_played }));
  // 复制进同一个存档文件夹时，目标原本就能打开这些存档，复制不改变什么，不提醒
  const warning = sameSaves
    ? null
    : newerWorldsWarning(
        versions,
        chosen.map((w) => ({ name: worldName(w), gameVersion: w.game_version })),
        targetInst === undefined ? null : targetInst.mcVersion,
      );
  const collision = foldersCollide(
    chosen.map((w) => w.dir_name),
    targetWorlds.map((w) => w.dir_name),
  );
  const submitReason = chosen.length === 0 ? COPY.nonePicked : lockReason;

  const submit = async () => {
    const refs: WorldRef[] = chosen.map((w) => ({ dir: w.dir_name, name: worldName(w) }));
    const outcome = await run(() => actions.copyWorlds(inst.id, refs, target), ACTION_ERROR.copyWorlds);
    if (outcome.ok) onClose();
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button variant="primary" icon="copy" disabledReason={submitReason} onClick={() => void submit()}>
        {COPY.copyConfirm}
      </Button>
    </>
  );

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={COPY.copyTitle}
      icon="copy"
      subtitle={COPY.copySubtitle(inst.name)}
      size="md"
      footer={footer}
      layoutKey={`${warning !== null}:${collision}:${shared}`}
    >
      <div ref={reflow} className={styles.body}>
        <Field label={COPY.copyTarget}>
          <Select value={target} onChange={setTarget} options={options} block />
        </Field>
        <WorldPicker items={items} picked={picked} onChange={setPicked} />
        <Appear>
          {warning !== null && <WarnNote key="newer">{warning}</WarnNote>}
          {shared && targetInst !== undefined && (
            <p key="shared" className={styles.hint}>
              {COPY.sharedSaves(targetInst.name)}
            </p>
          )}
          {collision && (
            <p key="collision" className={styles.hint}>
              {sameSaves ? COPY.copySameSavesNumbered : COPY.copyNumberedOnCollision}
            </p>
          )}
        </Appear>
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------- 重命名

export interface RenameWorldModalProps {
  inst: InstanceSummary;
  world: WorldRef;
  lockReason: string | undefined;
  onClose(): void;
}

export function RenameWorldModal({ inst, world, lockReason, onClose }: RenameWorldModalProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  const [name, setName] = useState(world.name);
  // 校验与提交用同一个去掉首尾空白的名字
  const trimmed = name.trim();
  const nameError = levelNameError(trimmed);
  const submitReason = nameError !== null ? nameError : lockReason;

  const submit = async () => {
    const outcome = await run(() => actions.renameWorld(inst.id, world.dir, trimmed), ACTION_ERROR.renameWorld);
    if (outcome.ok) onClose();
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button variant="primary" disabledReason={submitReason} onClick={() => void submit()}>
        {COPY.renameConfirm}
      </Button>
    </>
  );

  return (
    <Modal open onClose={onClose} closeOnScrim={false} title={COPY.renameTitle} icon="edit" subtitle={world.name} size="sm" footer={footer} layoutKey="rename">
      <Field label={COPY.renameLabel} hint={COPY.renameHint} error={nameError === null ? undefined : nameError} reserve>
        <TextInput
          size="md"
          value={name}
          onChange={setName}
          onEnter={() => {
            if (submitReason === undefined) void submit();
          }}
          {...{ [AUTOFOCUS_ATTR]: "" }}
        />
      </Field>
    </Modal>
  );
}
