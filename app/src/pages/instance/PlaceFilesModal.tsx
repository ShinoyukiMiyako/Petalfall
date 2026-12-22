// 拖进窗口、或在导入整合包时选到的存档、资源包与光影、数据包，以及拖入的 Mod：问放进哪个实例，再交给已有的导入与添加。
// 实例页按路由里的 place 打开（见 state/route），默认放进本实例，可改放进别的实例（安装中的没有可放的地方，不列），页面不跟着换。
// 存档走导入存档弹窗（多一个实例下拉）；资源包与光影走「资源」标签的本地添加；数据包还要选放进哪个存档，走数据包弹窗的本地添加。
// 各自的禁用原因与原处的按钮同一条，换了实例跟着换。

import { useState } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { canPlaceMods, type PackFile, type PlaceRequest } from "../../domain/local-files";
import { lastSegment } from "../../domain/paths";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useInstanceContent } from "../../state/queries/instance";
import { Button } from "../../ui/Button";
import { Field } from "../../ui/Field";
import { List, ListRow } from "../../ui/ListRow";
import { Modal } from "../../ui/Modal";
import { Select, type SelectOption } from "../../ui/Select";
import { Tag } from "../../ui/Tag";
import { DATA_PACK_COPY, RESOURCES_LOCK_REASON, WORLD_OPS_COPY } from "./copy";
import { dataPackWriteReason } from "./DataPacksModal";
import { sortWorlds, worldName } from "./model";
import styles from "./move.module.css";
import { useInstanceOps } from "./ops";
import { PLACE_COPY } from "./place-copy";
import { useWorldOps } from "./WorldBackupsModal";
import { ImportWorldsModal } from "./WorldOpsModals";

export interface PlaceFilesModalProps {
  request: PlaceRequest;
  /** 打开它的实例页的实例：默认放进它，下拉里标为「此实例」。 */
  home: string;
  onClose(): void;
}

/** 实例下拉：选中的实例与可选的实例。 */
interface TargetPick {
  options: readonly SelectOption<string>[];
  onChange(id: string): void;
}

export function PlaceFilesModal({ request, home, onClose }: PlaceFilesModalProps) {
  const instances = useLauncherSelector((s) => s.instances);
  const [target, setTarget] = useState(home);
  if (request.kind === "mods") {
    const candidates = instances.filter(canPlaceMods).sort((a, b) => Number(b.id === home) - Number(a.id === home));
    const inst = candidates.find((i) => i.id === target) ?? candidates[0];
    const options = candidates.map((i) => targetOption(i, home));
    return <PlaceMods inst={inst} paths={request.paths} pick={{ options, onChange: setTarget }} onClose={onClose} />;
  }
  // 选过的实例被删了就回到本实例：本实例随页面在，页面在它就在
  const chosen = instances.find((i) => i.id === target);
  const inst = chosen !== undefined ? chosen : instances.find((i) => i.id === home);
  if (inst === undefined) throw new Error(`放进实例的弹窗开在已不存在的实例「${home}」上`);
  // 与复制存档的目标下拉同样排：本实例总在第一个；选中的那个开始安装后仍列着，下拉不至于显示不出当前值
  const options: SelectOption<string>[] = instances
    .filter((i) => i.id === home || i.id === inst.id || i.status !== "installing")
    .sort((a, b) => Number(b.id === home) - Number(a.id === home))
    .map((i) => targetOption(i, home));
  const pick: TargetPick = { options, onChange: setTarget };
  switch (request.kind) {
    case "world":
      return <PlaceWorlds inst={inst} source={request.file} pick={pick} onClose={onClose} />;
    case "packs":
      return <PlacePacks inst={inst} files={request.files} pick={pick} onClose={onClose} />;
    case "data_packs":
      return <PlaceDataPacks inst={inst} files={request.files} pick={pick} onClose={onClose} />;
  }
}

function targetOption(inst: InstanceSummary, home: string): SelectOption<string> {
  return { value: inst.id, label: inst.id === home ? WORLD_OPS_COPY.thisInstance(inst.name) : inst.name, hint: inst.mcVersion === null ? undefined : inst.mcVersion };
}

interface PlaceProps {
  inst: InstanceSummary;
  pick: TargetPick;
  onClose(): void;
}

function TargetField({ inst, pick, label }: { inst: InstanceSummary; pick: TargetPick; label: string }) {
  return (
    <Field label={label}>
      <Select value={inst.id} onChange={pick.onChange} options={pick.options} block />
    </Field>
  );
}

function PlaceWorlds({ inst, source, pick, onClose }: PlaceProps & { source: string }) {
  const ops = useInstanceOps(inst);
  const worldOps = useWorldOps(inst, ops);
  // 已有存档读不到时不提重名，后端照样加序号
  const content = useInstanceContent(inst.id);
  const existing = content.status === "ready" ? content.data.worlds.map((w) => w.dir_name) : [];
  return <ImportWorldsModal inst={inst} source={source} existing={existing} lockReason={worldOps.manageReason} target={pick} onClose={onClose} />;
}

function Footer({ submitReason, onSubmit, onClose, loading }: { submitReason: string | undefined; onSubmit(): void; onClose(): void; loading?: boolean }) {
  return (
    <>
      <Button variant="ghost" onClick={onClose}>
        {PLACE_COPY.cancel}
      </Button>
      <Button variant="primary" icon="plus" disabledReason={submitReason} loading={loading} onClick={onSubmit}>
        {PLACE_COPY.add}
      </Button>
    </>
  );
}

function PlaceMods({ inst, paths, pick, onClose }: { inst: InstanceSummary | undefined; paths: readonly string[]; pick: TargetPick; onClose(): void }) {
  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={PLACE_COPY.modsTitle(paths.length)}
      icon="mod"
      size="md"
      footer={inst === undefined ? <Button onClick={onClose}>{PLACE_COPY.cancel}</Button> : <ModFooter inst={inst} paths={paths} onClose={onClose} />}
    >
      <div className={styles.body}>
        {inst === undefined ? <p className={styles.hint}>{PLACE_COPY.noModTargets}</p> : <TargetField inst={inst} pick={pick} label={PLACE_COPY.target} />}
        <List aria-label={PLACE_COPY.filesLabel}>
          {paths.map((path) => (
            <ListRow key={path} size="sm" title={lastSegment(path)} />
          ))}
        </List>
      </div>
    </Modal>
  );
}

function ModFooter({ inst, paths, onClose }: { inst: InstanceSummary; paths: readonly string[]; onClose(): void }) {
  const { modsReason } = useInstanceOps(inst);
  const actions = useLauncherActions();
  const run = useRunner();
  const [adding, setAdding] = useState(false);
  const submit = async () => {
    setAdding(true);
    const outcome = await run(() => actions.addLocalMods(inst.id, paths), ACTION_ERROR.addMod);
    setAdding(false);
    if (outcome.ok) onClose();
  };
  return <Footer submitReason={modsReason} loading={adding} onSubmit={() => void submit()} onClose={onClose} />;
}

function packTag(file: PackFile): string {
  return file.kind === "shader" ? PLACE_COPY.shaderTag : PLACE_COPY.resourcePackTag;
}

function packsTitle(files: readonly PackFile[]): string {
  const shaders = files.filter((f) => f.kind === "shader").length;
  if (shaders === 0) return PLACE_COPY.resourcePacksTitle(files.length);
  return shaders === files.length ? PLACE_COPY.shadersTitle(files.length) : PLACE_COPY.packsTitle;
}

function PlacePacks({ inst, files, pick, onClose }: PlaceProps & { files: readonly PackFile[] }) {
  const ops = useInstanceOps(inst);
  const run = useRunner();
  const actions = useLauncherActions();
  // 与「资源」标签的「从本地添加」同一条：只看实例有没有被别的任务占着，游戏开着不挡
  const submitReason = ops.work === null ? undefined : RESOURCES_LOCK_REASON.work[ops.work];
  const submit = async () => {
    const outcome = await run(
      () =>
        actions.addLocalPacks(
          inst.id,
          files.map((f) => f.path),
        ),
      ACTION_ERROR.addPack,
    );
    if (outcome.ok) onClose();
  };
  const only = files.length === 1 ? files[0] : null;
  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={packsTitle(files)}
      icon={files.every((f) => f.kind === "shader") ? "shader" : "resource-pack"}
      size="md"
      footer={<Footer submitReason={submitReason} onSubmit={() => void submit()} onClose={onClose} />}
    >
      <div className={styles.body}>
        <TargetField inst={inst} pick={pick} label={PLACE_COPY.target} />
        {only !== null ? (
          <p className={styles.hint}>{only.kind === "shader" ? PLACE_COPY.shaderOne(lastSegment(only.path)) : PLACE_COPY.resourcePackOne(lastSegment(only.path))}</p>
        ) : (
          <List aria-label={PLACE_COPY.filesLabel}>
            {files.map((f) => (
              <ListRow
                key={f.path}
                size="sm"
                title={lastSegment(f.path)}
                trailing={
                  <Tag tone="neutral" size="sm">
                    {packTag(f)}
                  </Tag>
                }
              />
            ))}
          </List>
        )}
      </div>
    </Modal>
  );
}

function PlaceDataPacks({ inst, files, pick, onClose }: PlaceProps & { files: readonly string[] }) {
  const ops = useInstanceOps(inst);
  const worldOps = useWorldOps(inst, ops);
  const run = useRunner();
  const actions = useLauncherActions();
  const content = useInstanceContent(inst.id);
  const worlds = content.status === "ready" ? sortWorlds(content.data.worlds) : [];
  // 默认放进最近游玩的存档；换了实例、或选过的存档已不在时同样回到它
  const [world, setWorld] = useState<string | null>(null);
  const picked = worlds.find((w) => w.dir_name === world);
  const shown = picked !== undefined ? picked : worlds.length > 0 ? worlds[0] : null;
  const worldOptions: SelectOption<string>[] = worlds.map((w) => ({ value: w.dir_name, label: worldName(w) }));
  const empty = content.status === "ready" && worlds.length === 0;
  const submitReason =
    content.status === "loading" ? PLACE_COPY.worldsLoading : content.status === "error" ? errorText(content.error) : shown === null ? PLACE_COPY.noWorldsReason : dataPackWriteReason(inst, ops, worldOps);

  const submit = async () => {
    if (shown === null) throw new Error("没有选中存档却提交了数据包");
    const outcome = await run(async () => {
      const names = await actions.addDataPacks(inst.id, shown.dir_name, files);
      for (const name of names) actions.toast("success", DATA_PACK_COPY.added(name));
    }, DATA_PACK_COPY.error.add);
    if (outcome.ok) onClose();
  };

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={PLACE_COPY.dataPacksTitle(files.length)}
      icon="datapack"
      size="md"
      footer={<Footer submitReason={submitReason} onSubmit={() => void submit()} onClose={onClose} />}
    >
      <div className={styles.body}>
        <TargetField inst={inst} pick={pick} label={PLACE_COPY.target} />
        <Field label={PLACE_COPY.world} hint={empty ? PLACE_COPY.noWorlds : undefined} error={content.status === "error" ? errorText(content.error) : undefined} reserve>
          <Select value={shown === null ? null : shown.dir_name} onChange={setWorld} options={worldOptions} disabled={shown === null} block />
        </Field>
        {files.length === 1 ? (
          <p className={styles.hint}>{PLACE_COPY.dataPackOne(lastSegment(files[0]))}</p>
        ) : (
          <List aria-label={PLACE_COPY.filesLabel}>
            {files.map((path) => (
              <ListRow key={path} size="sm" title={lastSegment(path)} />
            ))}
          </List>
        )}
      </div>
    </Modal>
  );
}
