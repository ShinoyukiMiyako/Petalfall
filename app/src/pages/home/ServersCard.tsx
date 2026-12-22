// 固定的服务器：在线人数、版本与延迟信号。右上角的加号从游戏的多人服务器列表里挑服务器固定，也可以输入地址固定；
// 主页可见期间每 60 秒重测一次（后端单台限时 3 秒、结果缓存 60 秒）。
// 单台测速分不出是本机断网还是服务器宕机，后端也不另给字段，由全应用的联网状态来分：
// 本机离线时整张卡在副标题注明「本机离线」并暂停测速，每台的信号都不下结论（不标连不上），
// 在线人数与上次在线照旧取上一次的结果；恢复联网立即重测一次。
// 每行的「加入」以记住的实例直接启动并进服；没记住（或记住的已不可用）时弹实例选择，可以顺手记住这次的选择。

import { AnimatePresence, motion, useIsPresent } from "framer-motion";
import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { Icon } from "../../art/Icon";
import { serverHue } from "../../art/illustrations/seed";
import { ACTION_ERROR, LAUNCH_COPY, LOADER_NAME, SLOW_LOADING_HINT } from "../../copy/flows";
import { SHORTCUT_COPY } from "../../copy/shortcut";
import type { InstanceSummary } from "../../domain/adapt";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { formatRelative } from "../../domain/format";
import { useLoadingGate } from "../../lib/loading-gate";
import { springs } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useInsertItem } from "../../lib/useInsertItem";
import { useMounted } from "../../lib/useMounted";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import { useOnline } from "../../state/online";
import { useKnownServers, usePinnedServers, useServerStatus, type KnownServerDto, type PinnedServerDto } from "../../state/queries/home";
import type { ResourceResult } from "../../state/resource";
import { activeSessions, savesBusyIds } from "../../state/selectors";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card, type ResponsiveValue } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { Checkbox } from "../../ui/Checkbox";
import { EmptyState } from "../../ui/EmptyState";
import { Field } from "../../ui/Field";
import { IconButton } from "../../ui/IconButton";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import type { MenuEntry } from "../../ui/Menu";
import { MenuButton } from "../../ui/MenuButton";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { MoreMenu } from "../../ui/MoreMenu";
import { Popover } from "../../ui/Popover";
import { RADIO_MAX_OPTIONS, RADIO_MIN_OPTIONS, RadioGroup } from "../../ui/RadioGroup";
import { Select } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { TextInput } from "../../ui/TextInput";
import { Thumb } from "../../ui/Thumb";
import { Tooltip } from "../../ui/Tooltip";
import { HOME_COPY } from "./copy";
import { SKELETON_SIZE } from "./layout";
import { PinAddressDialog } from "./PinAddressDialog";
import { useReportOnce } from "./report";
import {
  SIGNAL_BARS,
  admissionBlocks,
  busySessions,
  defaultJoinChoice,
  joinBlock,
  joinCandidates,
  joinPlan,
  pinCandidates,
  pinMenuPlan,
  rememberedGone,
  sameAdmissionBlocks,
  sameBusySessions,
  serverRows,
  shownProbeError,
  type AdmissionBlock,
  type BusySession,
  type JoinBlock,
  type JoinPlan,
  type ProbeState,
  type ServerRow,
} from "./servers";
import s from "./home.module.css";

/** 主页可见时重测延迟与人数的间隔。 */
export const SERVER_REFRESH_MS = 60_000;
/** 骨架行数：固定列表还没读出来时不知道有几台，按两行占位。 */
const SKELETON_ROWS = 2;

/** 挑选弹窗底栏的「关闭」：列表挑空之后焦点交给它。 */
const PICKER_CLOSE_ATTR = "data-picker-close";
/** 行上的实例选择面板为什么打开：加入服务器，或为建桌面快捷方式选实例。 */
type PickerPurpose = "join" | "shortcut";
/** 服务器行上记着地址：取消固定回来时认出焦点是不是还在这一行。 */
const SERVER_ROW_ATTR = "data-server-row";
/** 卡片头的加号：取消固定后接手焦点。 */
const PIN_BUTTON_ATTR = "data-pin-server";

/** 只作说明的禁用项：菜单不会执行禁用项，真被执行说明菜单的禁用判定坏了。 */
function inert(): never {
  throw new Error("禁用的菜单项不应被执行");
}

export function ServersCard({ span }: { span: ResponsiveValue }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const pinned = usePinnedServers();
  const status = useServerStatus();
  const known = useKnownServers();
  const online = useOnline();
  // 实例列表只在重扫时换引用；会话只取占着游戏进程的各局的实例与它在加载还是运行，按值比较，
  // 下载进度与游戏日志每 100 ms 换一份会话，都不让这张卡重渲染
  const instances = useLauncherSelector((st) => st.instances);
  const instancesListed = useLauncherSelector((st) => st.status.instances.kind === "ready");
  const selectedInstanceId = useLauncherSelector((st) => st.selectedInstanceId);
  const busy = useLauncherSelector((st) => busySessions(activeSessions(st)), sameBusySessions);
  // 存档正在备份、恢复或导出的实例：后端拒绝启动，「加入」与实例选择据此带原因禁用
  const savesBusy = useLauncherSelector(savesBusyIds, shallowArrayEqual);
  // 被准入规则挡住的实例（另一局正在加载，或另一局占着同一个工作目录）：同样带原因禁用，按值比较
  const admissions = useLauncherSelector(admissionBlocks, sameAdmissionBlocks);
  const gate = useLoadingGate(pinned.status === "loading");
  // 挑选弹窗打开过才挂上，之后保持挂载好播完关闭的退场。
  // 每次打开换一个 session，弹窗里「刚点过」的记录随之清空
  const [picker, setPicker] = useState<{ session: number; open: boolean } | null>(null);
  const openPicker = () => setPicker((p) => ({ session: p === null ? 1 : p.session + 1, open: true }));
  const closePicker = () => setPicker((p) => (p === null ? p : { ...p, open: false }));
  // 输入地址的弹窗同样打开过才挂上；每次打开换一个 session，上次填了一半的名称与地址不留
  const [manual, setManual] = useState<{ session: number; open: boolean } | null>(null);
  const openManual = () => setManual((m) => ({ session: m === null ? 1 : m.session + 1, open: true }));
  const closeManual = () => setManual((m) => (m === null ? m : { ...m, open: false }));
  // 地址也是行的 key，编辑弹窗挂在卡片上，换地址时才能独立播完退场。
  const [edit, setEdit] = useState<{ session: number; open: boolean; server: PinnedServerDto } | null>(null);
  const openEdit = (server: PinnedServerDto) => setEdit((e) => ({ session: e === null ? 1 : e.session + 1, open: true, server }));
  const closeEdit = () => setEdit((e) => (e === null || e.session !== edit?.session ? e : { ...e, open: false }));
  const [saving, setSaving] = useState(false);
  const save = async (next: PinnedServerDto[]) => {
    setSaving(true);
    const result = await run(() => actions.setPinnedServers(next), ACTION_ERROR.servers);
    setSaving(false);
    return result.ok;
  };
  useReportOnce(known.status === "error" ? known.error : null, HOME_COPY.knownError);

  const reloadStatus = status.reload;
  const hasPinned = pinned.status === "ready" && pinned.data.length > 0;
  useEffect(() => {
    if (!hasPinned || !online) return;
    // 窗口不可见时不测，跳过的周期记着：还原时补一次，否则最长要对着隐藏前的结果再等一整个周期。
    // 没跳过周期的短暂最小化不补，结果还在有效期内
    let missed = false;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") reloadStatus();
      else missed = true;
    }, SERVER_REFRESH_MS);
    const onVisibility = () => {
      if (document.visibilityState !== "visible" || !missed) return;
      missed = false;
      reloadStatus();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [hasPinned, online, reloadStatus]);

  // 断网期间也会测速（断网时进主页、改固定列表），那时测到的连不上说明不了服务器：记下每份结果到手时是否在线，
  // 恢复联网后这份结果在重测回来之前不下结论
  const [probeOrigin, setProbeOrigin] = useState(() => ({ data: status.data, offline: !online }));
  if (probeOrigin.data !== status.data) setProbeOrigin({ data: status.data, offline: !online });
  const probe: ProbeState = !online ? "paused" : probeOrigin.data === status.data && probeOrigin.offline ? "retesting" : "live";

  const probing = status.status === "loading" || status.refreshing;
  const [pingErrorShown, setPingErrorShown] = useState<Error | null>(() => shownProbeError(status, null));
  const pingError = shownProbeError(status, pingErrorShown);
  if (pingError !== pingErrorShown) setPingErrorShown(pingError);
  const stackReflow = useReflow<HTMLDivElement>();

  const wasOnline = useRef(online);
  useEffect(() => {
    const reconnected = online && !wasOnline.current;
    wasOnline.current = online;
    if (reconnected && hasPinned) reloadStatus();
  }, [online, hasPinned, reloadStatus]);

  const pin = async (server: PinnedServerDto) => (await run(() => actions.togglePinServer(server), ACTION_ERROR.servers)).ok;
  const toggle = (server: PinnedServerDto) => void pin(server);
  // 行退场后「更多」跟着移除，焦点会掉回 body。这时行可能还在退场，也可能已经没了：
  // 焦点还在这一行或已经掉回 body 就交给卡片头的加号，玩家带去别处的不动
  const unpin = (server: PinnedServerDto) =>
    void pin(server).then((ok) => {
      if (!ok) return;
      const active = document.activeElement;
      const row = active === null ? null : active.closest(`[${SERVER_ROW_ATTR}]`);
      const lost = active === null || active === document.body;
      if (!lost && (row === null || row.getAttribute(SERVER_ROW_ATTR) !== server.address)) return;
      const plus = document.querySelector<HTMLElement>(`[${PIN_BUTTON_ATTR}]`);
      if (plus === null) throw new Error("服务器卡片头上找不到加号");
      plus.focus();
    });

  // 多人列表里挑的在前（或一条说明为什么没得挑），末尾总有「输入地址…」：没进过多人游戏的人也能固定朋友给的地址
  const knownItems = (): MenuEntry[] => {
    if (known.status === "loading") return [{ label: HOME_COPY.knownLoading, disabled: true, onSelect: inert }];
    if (known.status === "error") return [{ label: HOME_COPY.knownError, disabled: true, onSelect: inert }];
    if (known.data.length === 0) return [{ label: HOME_COPY.knownEmpty, disabled: true, onSelect: inert }];
    const candidates = pinCandidates(known.data);
    if (candidates.length === 0) return [{ label: HOME_COPY.allPinned, disabled: true, onSelect: inert }];
    const plan = pinMenuPlan(candidates);
    const items: MenuEntry[] = plan.inline.map((server) => ({ label: server.name, hint: server.address, icon: "pin", onSelect: () => toggle(server) }));
    if (plan.overflow !== null) items.push({ kind: "separator" }, { label: HOME_COPY.pickAll(plan.overflow), icon: "server", onSelect: openPicker });
    return items;
  };
  const addItems = (): MenuEntry[] => {
    const head = knownItems();
    const manualItem: MenuEntry = { label: HOME_COPY.enterAddress, icon: "edit", onSelect: openManual };
    // 「全部 N 台」前已有一条分隔线，「输入地址…」与它同在末尾一组，不再隔一条
    return head.some((item) => item.kind === "separator") ? [...head, manualItem] : [...head, { kind: "separator" }, manualItem];
  };

  const count = pinned.status === "ready" ? pinned.data.length : 0;
  const countLine = count > 0 ? HOME_COPY.serversSubtitle(count) : HOME_COPY.serversSubtitleEmpty;
  // 读取中先占住副标题这一行（null），台数到了原位淡入，卡头不因此变高、把下面的内容推下去。
  // 读取失败也照样占着：台数不知道，但重试读到后同一行填上，卡头在加载、失败、读到之间始终一样高
  const subtitle = pinned.status !== "ready" ? null : count > 0 && !online ? HOME_COPY.serversOffline(countLine) : countLine;

  const body = () => {
    if (pinned.status === "loading") throw new Error("固定列表还在读，加载门却放行了内容");
    if (pinned.status === "error") {
      return (
        <EmptyState
          scene="error"
          compact
          title={HOME_COPY.pinnedError}
          body={describeError(pinned.error)}
          action={
            <Button variant="secondary" icon="refresh" onClick={pinned.reload}>
              {HOME_COPY.retry}
            </Button>
          }
        />
      );
    }
    const rows = serverRows(pinned.data, status.data, probe, probing);
    const movingBlocked = saving || pinned.refreshing;
    const move = (index: number, offset: -1 | 1) => {
      const next = [...pinned.data];
      const target = index + offset;
      [next[index], next[target]] = [next[target], next[index]];
      void save(next);
    };
    const candidates = joinCandidates(instances);
    // 固定第一台、取消最后一台时空状态与列表在同一处交叉淡入淡出，最后一行随列表一起淡出；
    // 行数变化时下面的测速失败提示滑到新位置
    return (
      <div ref={stackReflow} className={s.serverStack}>
        <Appear>
          {rows.length === 0 ? (
            <EmptyState key="empty" scene="compass" compact title={HOME_COPY.serversEmptyTitle} body={HOME_COPY.serversEmptyBody} />
          ) : (
            <ServerList key="list" rows={rows}>
              {(row, index) => (
                <ServerRowView
                  row={row}
                  join={joinPlan(row.instance, instances, busy, savesBusy, admissions)}
                  instanceGone={rememberedGone(row.instance, instances, instancesListed)}
                  candidates={candidates}
                  selectedInstanceId={selectedInstanceId}
                  busy={busy}
                  savesBusy={savesBusy}
                  admissions={admissions}
                  onEdit={() => openEdit(pinned.data[index])}
                  orderItems={rows.length < 2 ? [] : [
                    { label: HOME_COPY.moveUp, icon: "arrow-up", disabled: index === 0 || movingBlocked, onSelect: () => move(index, -1) },
                    { label: HOME_COPY.moveDown, icon: "arrow-down", disabled: index === rows.length - 1 || movingBlocked, onSelect: () => move(index, 1) },
                  ]}
                  onUnpin={() => unpin(pinned.data[index])}
                />
              )}
            </ServerList>
          )}
        </Appear>
        <Appear>
          {rows.length > 0 && pingError !== null && (
            <Callout
              key="ping-error"
              tone="danger"
              fullText
              action={
                // 重测途中提示留着，按钮转圈说明正在重测
                <Button variant="ghost" size="sm" icon="refresh" loading={probing} onClick={status.reload}>
                  {HOME_COPY.retry}
                </Button>
              }
            >
              {HOME_COPY.pingError(describeError(pingError))}
            </Callout>
          )}
        </Appear>
      </div>
    );
  };

  return (
    <Card span={span}>
      <CardHeader
        level={2}
        title={HOME_COPY.serversTitle}
        subtitle={subtitle}
        icon="server"
        actions={<MenuButton items={addItems()} placement="bottom-end" trigger={(props) => <IconButton {...props} {...{ [PIN_BUTTON_ATTR]: "" }} icon="plus" variant="secondary" size="sm" label={HOME_COPY.pinServer} />} />}
      />
      <Loadable
        view={gate.view}
        skeleton={
          <div className={s.rowSkeletons}>
            {Array.from({ length: SKELETON_ROWS }, (_, i) => (
              <span key={i} className={s.rowSkeleton}>
                <Skeleton shape="square" size={SKELETON_SIZE.rowThumb} />
                <span className={s.rowSkeletonText}>
                  <Skeleton shape="text" width="60%" className={s.skeletonBody} />
                  <Skeleton shape="text" lines={2} className={s.skeletonCaption} />
                </span>
              </span>
            ))}
          </div>
        }
      >
        {body}
      </Loadable>
      <Appear itemClassName={s.rowSlowHint}>
        {gate.slow && (
          <span key="slow" className={s.slowHint}>
            {SLOW_LOADING_HINT}
          </span>
        )}
      </Appear>
      {/* 三个弹窗各自从 1 数 session，又是同一层的兄弟：key 带上前缀才不会重复 */}
      {picker !== null && <ServerPicker key={`picker-${picker.session}`} open={picker.open} known={known} onPin={pin} onClose={closePicker} />}
      {manual !== null && <PinAddressDialog key={`manual-${manual.session}`} open={manual.open} onClose={closeManual} />}
      {edit !== null && pinned.status === "ready" && (
        <EditServerDialog
          key={`edit-${edit.session}`}
          open={edit.open}
          server={edit.server}
          servers={pinned.data}
          saving={saving || pinned.refreshing}
          onSave={save}
          onClose={closeEdit}
        />
      )}
    </Card>
  );
}

/**
 * 固定服务器的行：新固定的一台淡入，取消固定的原地淡出并让出位置，其余行沿 settle 滑到新位置。
 * 挂载时就在的行不播入场，跟着卡片出现。不能用 AnimatePresence 的 initial={false} 来做：它会让行里之后才挂载的
 * 元素（测速结果到达时的淡入）也永远跳过入场。
 */
function ServerList({ rows, children }: { rows: readonly ServerRow[]; children: (row: ServerRow, index: number) => ReactNode }) {
  const mounted = useMounted();
  const reflow = useReflow<HTMLUListElement>();
  return (
    <ul ref={reflow} className={s.serverList}>
      <AnimatePresence mode="popLayout">
        {rows.map((row, index) => (
          <ServerItem key={row.address} address={row.address} entering={mounted.current}>
            {children(row, index)}
          </ServerItem>
        ))}
      </AnimatePresence>
    </ul>
  );
}

interface ServerItemProps {
  /** popLayout 把退场的行抽出布局时要量这个 li，由 AnimatePresence 递进来。 */
  ref?: Ref<HTMLLIElement>;
  address: string;
  entering: boolean;
  children: ReactNode;
}

/** 一行。退场中的那一行带 inert：它叠在滑上来的下一行上淡出，已经不是列表的一行，点不到也聚焦不到。 */
function ServerItem({ ref, address, entering, children }: ServerItemProps) {
  const present = useIsPresent();
  // li 外面不能再包 Appear 的那层 div：增删参数按减少动画的生效值取，减少动画时只留透明度
  const item = useInsertItem();
  return (
    <motion.li
      ref={ref}
      {...{ [SERVER_ROW_ATTR]: address }}
      className={s.serverRow}
      inert={!present}
      initial={entering ? item.initial : false}
      animate={item.animate}
      exit={item.exit}
      transition={springs.settle}
    >
      {children}
    </motion.li>
  );
}

// 后端按主机和数值端口去重，只保留第一条。编辑时要在写入前拦住冲突，避免挤掉另一台及其记住的实例。
// 裸 IPv6 不拆端口，地址是否合法仍交给与手动固定相同的后端校验。
function addressKey(raw: string): string {
  const address = raw.trim().toLowerCase();
  const parts = /^\[([^\]]+)\](?::(\+?\d+))?$/.exec(address) ?? /^([^:]+):(\+?\d+)$/.exec(address);
  const host = parts === null ? address : parts[1];
  const port = parts?.[2] === undefined ? 25565 : Number(parts[2]);
  return `${host}:${port}`;
}

interface EditServerDialogProps {
  open: boolean;
  server: PinnedServerDto;
  servers: readonly PinnedServerDto[];
  saving: boolean;
  onSave: (next: PinnedServerDto[]) => Promise<boolean>;
  onClose: () => void;
}

function EditServerDialog({ open, server, servers, saving, onSave, onClose }: EditServerDialogProps) {
  // 固定时名称留空，后端存的名称就是当时的地址。照原样预填的话，只改地址保存会把旧地址当成自定义名称存回去；
  // 留空交给后端按新地址补
  const [name, setName] = useState(server.name === server.address ? "" : server.name);
  const [address, setAddress] = useState(server.address);
  const index = servers.findIndex((s) => s.address === server.address);
  const key = addressKey(address);
  const duplicate = servers.some((s, i) => i !== index && addressKey(s.address) === key);
  const blocked = address.trim() === "" ? HOME_COPY.addressRequired : duplicate ? HOME_COPY.addressDuplicate : undefined;

  const submit = async () => {
    if (saving || blocked !== undefined || index < 0) return;
    const next = [...servers];
    next[index] = { ...servers[index], name: name.trim(), address: address.trim() };
    if (await onSave(next)) onClose();
  };

  return (
    <Modal
      open={open && index >= 0}
      onClose={onClose}
      closeOnScrim={false}
      size="sm"
      icon="server"
      title={HOME_COPY.editServerTitle}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {HOME_COPY.cancel}
          </Button>
          <Button variant="primary" icon="check" loading={saving} disabledReason={blocked} onClick={() => void submit()}>
            {HOME_COPY.saveServer}
          </Button>
        </>
      }
    >
      <div className={s.addressForm}>
        <Field label={HOME_COPY.addressNameLabel} optional hint={HOME_COPY.addressNameHint}>
          <TextInput value={name} onChange={setName} spellCheck={false} autoComplete="off" onEnter={() => void submit()} {...{ [AUTOFOCUS_ATTR]: "" }} />
        </Field>
        <Field label={HOME_COPY.addressLabel} error={blocked} reserve>
          <TextInput value={address} onChange={setAddress} placeholder={HOME_COPY.addressPlaceholder} spellCheck={false} autoComplete="off" onEnter={() => void submit()} />
        </Field>
      </div>
    </Modal>
  );
}

interface ServerPickerProps {
  open: boolean;
  known: ResourceResult<KnownServerDto[]>;
  /** 固定成功为 true；失败已经报告过，为 false。 */
  onPin: (server: PinnedServerDto) => Promise<boolean>;
  onClose: () => void;
}

/** 加号菜单放不下时的完整挑选：固定一台就从列表里消失，挑完了说明一句，不自动关闭（常常一次固定好几台）。 */
function ServerPicker({ open, known, onPin, onClose }: ServerPickerProps) {
  // 点过的立即从列表里拿掉，不等多人列表重读：固定是「切换」，同一行连点两下会先固定再取消。
  // 固定失败（已经报告过）再放回来，可以重试
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set());
  // 点过的那一行连同焦点一起从 DOM 里拿掉，焦点会掉到 body，连续固定时每次都得从头找位置。
  // 记下它在列表里的位置，渲染后把焦点交给原位置上的下一行；它是最后一行就交给上一行，列表空了交给「关闭」
  const bodyRef = useRef<HTMLDivElement>(null);
  const refocusAt = useRef<number | null>(null);
  useLayoutEffect(() => {
    const index = refocusAt.current;
    if (index === null) return;
    refocusAt.current = null;
    const root = bodyRef.current;
    if (root === null) throw new Error("服务器挑选弹窗的列表尚未挂载");
    // 整行可点的列表行渲染为 li 里的按钮。刚固定的那一行还在原处淡出（inert，聚焦不了），不算接手的候选；
    // 挑空时整个列表连同最后一行淡出，那一层带 inert，里面的行同样不算
    const rows = [...root.querySelectorAll<HTMLElement>("li > button")].filter((el) => el.closest("[inert]") === null);
    const target = rows.length > 0 ? rows[Math.min(index, rows.length - 1)] : root.closest('[role="dialog"]')?.querySelector<HTMLElement>(`[${PICKER_CLOSE_ATTR}]`);
    if (target === null || target === undefined) throw new Error("服务器挑选弹窗里找不到接手焦点的控件");
    target.focus();
  });
  const pick = (server: PinnedServerDto, index: number) => {
    refocusAt.current = index;
    setPicked((prev) => new Set(prev).add(server.address));
    void onPin(server).then((ok) => {
      if (ok) return;
      setPicked((prev) => {
        const next = new Set(prev);
        next.delete(server.address);
        return next;
      });
    });
  };

  const body = () => {
    // 固定之后多人列表会重读；重读期间手里的旧列表照常可用，只有一份都没有时才说明原因
    if (known.data === undefined) {
      if (known.status === "error") return <EmptyState key="error" scene="error" compact title={HOME_COPY.knownError} body={describeError(known.error)} />;
      return <EmptyState key="loading" icon="server" compact title={HOME_COPY.knownLoading} />;
    }
    const candidates = pinCandidates(known.data).filter((server) => !picked.has(server.address));
    if (candidates.length === 0) return <EmptyState key="done" icon="check-circle" compact title={HOME_COPY.allPinned} />;
    return (
      <List key="list">
        {candidates.map((server, index) => (
          <ListRow
            key={server.address}
            leading={<Icon name="pin" size={18} />}
            title={server.name}
            meta={server.address}
            ariaLabel={HOME_COPY.pickerPin(server.name)}
            onClick={() => pick(server, index)}
          />
        ))}
      </List>
    );
  };
  return (
    <Modal
      open={open}
      onClose={onClose}
      size="sm"
      icon="server"
      title={HOME_COPY.pickerTitle}
      subtitle={HOME_COPY.pickerSubtitle}
      footer={
        <Button variant="secondary" onClick={onClose} {...{ [PICKER_CLOSE_ATTR]: "" }}>
          {HOME_COPY.close}
        </Button>
      }
    >
      {/* 挑空时列表连同最后一行淡出、「都已固定」在同一处淡入，弹窗随内容收缩；多人列表读完换上列表同理 */}
      <div ref={bodyRef}>
        <Appear>{body()}</Appear>
      </div>
    </Modal>
  );
}

interface ServerRowViewProps {
  row: ServerRow;
  join: JoinPlan;
  /** 记住的实例已经不在实例列表里：菜单不再写它的 id，改说它不在了。 */
  instanceGone: boolean;
  /** 能用来加入服务器的实例，已排好序。 */
  candidates: readonly InstanceSummary[];
  selectedInstanceId: string | null;
  /** 占着游戏进程的各局；实例选择里选中其中一局的实例时「加入服务器」带原因禁用。 */
  busy: readonly BusySession[];
  /** 存档正在备份、恢复或导出的实例；实例选择里选中它时同样带原因禁用。 */
  savesBusy: readonly string[];
  /** 被准入规则挡住的实例；实例选择里选中它时同样带原因禁用。 */
  admissions: readonly AdmissionBlock[];
  onEdit: () => void;
  orderItems: MenuEntry[];
  onUnpin: () => void;
}

/**
 * 不能拿来加入的原因：占着游戏进程的实例再启动是空操作，加载阶段写「正在启动」；正在移到别的游戏目录、正在复制、存档在备份或恢复、
 * 别的实例正以它为基底、继承链上的基底正忙、被准入规则挡住时后端拒绝启动。移动、复制、基底正忙与准入跟启动胶囊、存档行「进入」说同一句。
 */
function blockReason(instanceId: string, block: JoinBlock): string {
  switch (block.kind) {
    case "moving":
      return LAUNCH_COPY.moving;
    case "cloning":
      return LAUNCH_COPY.cloning;
    case "backingUp":
      return HOME_COPY.joinBackingUp(instanceId);
    case "inherited":
      return HOME_COPY.joinInherited(instanceId, block.usedBy);
    case "base_busy":
      return LAUNCH_COPY.baseBusy(block.base, block.activity);
    case "loading":
    case "working_dir":
      return LAUNCH_COPY.admission(block);
    case "busy":
      return block.phase === "running" ? HOME_COPY.joinRunning(instanceId) : HOME_COPY.joinLaunching(instanceId);
  }
}

function ServerRowView({ row, join, instanceGone, candidates, selectedInstanceId, busy, savesBusy, admissions, onEdit, orderItems, onUnpin }: ServerRowViewProps) {
  const { copyText, tier } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const now = useNow(30_000);
  // 测速结果没到时 MOTD 与在线人数两行先占着（前 300 ms 隐身，之后是骨架），到了原位淡入，行不变高。
  // 版本号跟着这两行一起出现：等过结果的行，它到了也淡入；挂载时就有结果的照常直接显示
  const detailGate = useLoadingGate(row.awaiting);
  const detailsShown = detailGate.view === "content";
  const [waited, setWaited] = useState(!detailsShown);
  if (!detailsShown && !waited) setWaited(true);
  const [copied, setCopied] = useState(false);
  // 实例选择锚在「加入」上：从「更多」菜单打开时也锚在这里。打开过才挂上，之后保持挂载好播完关闭的退场；
  // 每次打开换一个 session，选择与「记住」都从默认值开始
  const joinRef = useRef<HTMLSpanElement>(null);
  // 还没选加入用的实例时建快捷方式也用这块面板选实例，purpose 为 shortcut：确认键改成建快捷方式，不问记不记住
  const [picker, setPicker] = useState<{ session: number; open: boolean; anchor: Element; remember: boolean; purpose: PickerPurpose } | null>(null);
  const openPicker = (remember: boolean, purpose: PickerPurpose = "join") => {
    const anchor = joinRef.current;
    if (anchor === null) throw new Error("服务器行的「加入」尚未挂载");
    setPicker((p) => ({ session: p === null ? 1 : p.session + 1, open: true, anchor, remember, purpose }));
  };
  const closePicker = () => setPicker((p) => (p === null ? p : { ...p, open: false }));
  const pickerId = useId();
  const pickerOpen = picker !== null && picker.open;
  // 没记住时点「加入」就弹实例选择；从「更多」菜单打开时面板也锚在它上面，打开期间同样标展开
  const anchorsPicker = join.kind === "pick" || pickerOpen;

  const quickPlay = (instanceId: string) =>
    run(() => actions.quickPlay(instanceId, { kind: "multiplayer", address: row.address }), ACTION_ERROR.launch(instanceId));
  const onJoin = () => {
    // 面板锚在它上面，开着时点它是收起，与别处弹出面板的触发器一致
    if (pickerOpen) closePicker();
    else if (join.kind === "direct") void quickPlay(join.instanceId);
    else openPicker(false);
  };
  // 先关掉选择再启动；要记住时先存下选择，存不下就报错且不启动，免得下次「加入」又和这次不一样
  const joinWith = async (instanceId: string, remember: boolean) => {
    closePicker();
    if (remember) {
      const saved = await run(() => actions.setPinnedServerInstance(row.address, instanceId), HOME_COPY.saveJoinError);
      if (!saved.ok) return;
    }
    await quickPlay(instanceId);
  };
  const forget = () => void run(() => actions.setPinnedServerInstance(row.address, null), HOME_COPY.saveJoinError);
  const createShortcut = (instanceId: string) =>
    void run(() => actions.createDesktopShortcut(instanceId, { kind: "multiplayer", address: row.address }, SHORTCUT_COPY.serverName(instanceId, row.name)), SHORTCUT_COPY.createError);
  const pick = (instanceId: string, remember: boolean) => {
    if (picker !== null && picker.purpose === "shortcut") {
      closePicker();
      createShortcut(instanceId);
    } else void joinWith(instanceId, remember);
  };
  const joinBlocked = join.kind === "direct" || join.kind === "pick" ? undefined : blockReason(join.instanceId, join);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), COPY_FEEDBACK_MS);
    return () => clearTimeout(timer);
  }, [copied]);

  // 失败时外壳已经弹过「复制失败」，这里只是不换成「已复制」
  const copy = () =>
    void copyText(row.address).then((written) => {
      if (written) setCopied(true);
    });

  const menu: MenuEntry[] = [
    { label: copied ? HOME_COPY.copied : HOME_COPY.copyAddress, icon: copied ? "check" : "copy", hint: row.address, onSelect: copy },
    { label: HOME_COPY.editServer, icon: "edit", onSelect: onEdit },
  ];
  if (row.instance !== null) {
    menu.push(
      {
        label: instanceGone ? HOME_COPY.rechooseJoinInstance : HOME_COPY.switchJoinInstance,
        icon: "switch",
        hint: instanceGone ? HOME_COPY.joinInstanceGone : row.instance,
        onSelect: () => openPicker(true),
      },
      { label: HOME_COPY.forgetJoinInstance, icon: "x", onSelect: forget },
    );
  }
  // 快捷方式用「加入」会用的那个实例；还没选或记住的已不能用时先选实例
  menu.push({ label: SHORTCUT_COPY.create, icon: "monitor", onSelect: () => (join.kind === "pick" ? openPicker(false, "shortcut") : createShortcut(join.instanceId)) });
  if (orderItems.length > 0) menu.push({ kind: "separator" }, ...orderItems);
  menu.push({ kind: "separator" }, { label: HOME_COPY.unpin, icon: "pin-off", onSelect: onUnpin });

  const signal = row.signal;
  const lit = signal.kind === "online" ? signal.bars : 0;
  // 这张卡在 compact（span 5）与 wide（span 3）两档最窄：在线时的延迟数字让位给名称，由信号格的名称与提示说出来；
  // 「无法连接」是结论，不能省，改写进文字列的第二行，那几格不亮的信号也不再画
  const narrow = tier !== "regular";
  const latencyLabel = narrow && signal.kind === "online" ? HOME_COPY.latencyLabel(signal.latencyMs) : undefined;
  const unreachableInText = narrow && signal.kind === "unreachable";
  const online = row.population.kind === "online" ? HOME_COPY.online(row.population.online, row.population.max) : null;
  const lastSeen = row.population.kind === "last-seen" ? HOME_COPY.lastOnline(formatRelative(row.population.at, now), row.population.online) : null;

  return (
    <>
      <Thumb url={row.favicon} kind="server" hue={serverHue(row.address)} size={40} />
      <div className={s.serverText} data-spread={unreachableInText || undefined}>
        <span className={s.serverName} title={detailsShown && row.versionName !== null ? `${row.name} · ${row.versionName}` : row.name}>
          <span className={s.ellipsis}>{row.name}</span>
          {detailsShown && row.versionName !== null && (
            <span className={s.serverVersion} data-late={waited || undefined}>
              {row.versionName}
            </span>
          )}
        </span>
        <Loadable
          view={detailGate.view}
          contentClassName={s.serverDetail}
          skeleton={
            <span className={s.serverDetail}>
              <Skeleton shape="text" width="70%" />
              <Skeleton shape="text" width="45%" />
            </span>
          }
        >
          {() => (
            <>
              {row.motd !== null && (
                <span className={s.serverMotd} title={row.motd}>
                  {row.motd}
                </span>
              )}
              {online !== null && (
                <span className={s.serverOnline} title={online}>
                  <span className={s.onlineDot} aria-hidden="true" />
                  <span className={s.ellipsis}>{online}</span>
                </span>
              )}
              {unreachableInText && (
                <span className={s.ping} data-state="unreachable">
                  {HOME_COPY.unreachable}
                </span>
              )}
              {lastSeen !== null && (
                <span className={s.serverLastSeen} title={lastSeen}>
                  {lastSeen}
                </span>
              )}
            </>
          )}
        </Loadable>
      </div>
      {!unreachableInText && (
        <span className={s.serverSide}>
          <Tooltip content={latencyLabel} disabled={latencyLabel === undefined}>
            <span
              className={s.signal}
              data-state={signal.kind}
              data-quality={signal.kind === "online" ? signal.quality : undefined}
              role={latencyLabel === undefined ? undefined : "img"}
              aria-label={latencyLabel}
              aria-hidden={latencyLabel === undefined || undefined}
            >
              {Array.from({ length: SIGNAL_BARS }, (_, i) => (
                <span key={i} className={s.signalBar} data-level={i + 1} data-on={i < lit || undefined} />
              ))}
            </span>
          </Tooltip>
          {/* 暂停测速时不逐台写字：副标题已经整体说明本机离线 */}
          {signal.kind !== "paused" && latencyLabel === undefined && (
            <span className={s.ping} data-state={signal.kind}>
              {signal.kind === "online" ? HOME_COPY.latency(signal.latencyMs) : signal.kind === "unreachable" ? HOME_COPY.unreachable : HOME_COPY.pinging}
            </span>
          )}
        </span>
      )}
      <span ref={joinRef} className={s.serverJoin}>
        <Button
          variant="secondary"
          size="sm"
          disabledReason={joinBlocked}
          aria-haspopup={anchorsPicker ? "dialog" : undefined}
          aria-expanded={anchorsPicker ? pickerOpen : undefined}
          aria-controls={pickerOpen ? pickerId : undefined}
          onClick={onJoin}
        >
          {HOME_COPY.join}
        </Button>
      </span>
      <MoreMenu size="sm" label={HOME_COPY.serverMore(row.name)} items={menu} />
      {picker !== null && (
        <JoinPicker
          key={picker.session}
          id={pickerId}
          open={picker.open}
          anchor={picker.anchor}
          server={row.name}
          candidates={candidates}
          selectedInstanceId={selectedInstanceId}
          busy={busy}
          savesBusy={savesBusy}
          admissions={admissions}
          rememberDefault={picker.remember}
          purpose={picker.purpose}
          onPick={pick}
          onClose={closePicker}
        />
      )}
    </>
  );
}

interface JoinPickerProps {
  id: string;
  open: boolean;
  anchor: Element;
  server: string;
  candidates: readonly InstanceSummary[];
  selectedInstanceId: string | null;
  busy: readonly BusySession[];
  savesBusy: readonly string[];
  admissions: readonly AdmissionBlock[];
  rememberDefault: boolean;
  purpose: PickerPurpose;
  onPick: (instanceId: string, remember: boolean) => void;
  onClose: () => void;
}

/**
 * 选用哪个实例加入：只列能加入服务器的实例；一个都没有时换成紧凑空状态（文案按用途取），不给复选框与主按钮。为建快捷方式选实例时不问记不记住，
 * 正在运行这类一时的占用也不挡：快捷方式要等双击时才启动。
 */
function JoinPicker({ id, open, anchor, server, candidates, selectedInstanceId, busy, savesBusy, admissions, rememberDefault, purpose, onPick, onClose }: JoinPickerProps) {
  const [choice, setChoice] = useState<string | null>(() => defaultJoinChoice(candidates, selectedInstanceId));
  const [remember, setRemember] = useState(rememberDefault);
  // 开着的时候实例列表可能变了（被删除、开始安装）：选中的那一项不在候选里就退回默认
  const current = choice !== null && candidates.some((c) => c.id === choice) ? choice : defaultJoinChoice(candidates, selectedInstanceId);
  // 默认选中的当前实例常常就是正在运行的那个：照常列出、可以改选，只是不能拿它加入
  const chosen = candidates.find((c) => c.id === current);
  const block = chosen === undefined || purpose === "shortcut" ? null : joinBlock(chosen, busy, savesBusy, admissions);
  const blocked = current === null || block === null ? undefined : blockReason(current, block);
  const title = purpose === "join" ? HOME_COPY.joinPickerTitle : SHORTCUT_COPY.pickerTitle;
  const label = purpose === "join" ? HOME_COPY.joinPickerLabel(server) : SHORTCUT_COPY.pickerLabel(server);
  return (
    <Popover id={id} open={open} anchor={anchor} onClose={onClose} placement="bottom-end" autoFocus aria-label={label} className={s.joinPanel}>
      {current === null ? (
        <EmptyState
          icon="server"
          compact
          title={purpose === "join" ? HOME_COPY.joinEmptyTitle : SHORTCUT_COPY.pickerEmptyTitle}
          body={purpose === "join" ? HOME_COPY.joinEmptyBody : SHORTCUT_COPY.pickerEmptyBody}
        />
      ) : (
        <div className={s.joinBody}>
          <span className={s.joinTitle}>{title}</span>
          <JoinChoice candidates={candidates} value={current} label={title} onChange={setChoice} />
          {purpose === "join" && <Checkbox checked={remember} onChange={setRemember} label={HOME_COPY.rememberChoice} />}
          <div className={s.joinFoot}>
            <Button variant="primary" size="sm" disabledReason={blocked} onClick={() => onPick(current, remember)}>
              {purpose === "join" ? HOME_COPY.joinServer : SHORTCUT_COPY.pickerAction}
            </Button>
          </div>
        </div>
      )}
    </Popover>
  );
}

function versionLine(inst: InstanceSummary): string | null {
  if (inst.mcVersion === null) return null;
  return HOME_COPY.joinVersion(inst.mcVersion, inst.loader === "vanilla" ? null : LOADER_NAME[inst.loader]);
}

/**
 * 候选的单选：单选组只收 2 到 6 项，所以只有一个候选时直接写明用它，7 个以上改用下拉选择（与单选组的用法约定一致）。
 */
function JoinChoice({ candidates, value, label, onChange }: { candidates: readonly InstanceSummary[]; value: string; label: string; onChange: (id: string) => void }) {
  if (candidates.length < RADIO_MIN_OPTIONS) {
    const only = candidates[0];
    const version = versionLine(only);
    return (
      <span className={s.joinOption}>
        <span className={s.ellipsis}>{only.name}</span>
        {version !== null && <span className={s.joinVersion}>{HOME_COPY.joinVersionInline(version)}</span>}
      </span>
    );
  }
  if (candidates.length > RADIO_MAX_OPTIONS) {
    const options = candidates.map((inst) => {
      const version = versionLine(inst);
      return version === null ? { value: inst.id, label: inst.name } : { value: inst.id, label: inst.name, hint: version };
    });
    return <Select size="sm" block value={value} onChange={onChange} options={options} ariaLabel={label} />;
  }
  return (
    <RadioGroup
      className={s.joinList}
      value={value}
      onChange={onChange}
      ariaLabel={label}
      options={candidates.map((inst) => {
        const version = versionLine(inst);
        return {
          value: inst.id,
          label: (
            <span className={s.joinOption}>
              <span className={s.ellipsis}>{inst.name}</span>
              {version !== null && <span className={s.joinVersion}>{HOME_COPY.joinVersionInline(version)}</span>}
            </span>
          ),
        };
      })}
    />
  );
}
