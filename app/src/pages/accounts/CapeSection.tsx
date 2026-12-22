// 「更换皮肤」弹窗的披风区，挂在皮肤区下方、弹窗内容的最后。披风与皮肤各自一次请求，不绑在同一次确认里。
// - 正版：列出此账户拥有的披风（正面小图与名称）和「不显示披风」，点一项即切换，一次点击一次请求；点当前那一项不发请求。
//   列表每次打开弹窗都向服务器现查（useOwnedCapes）。换好后列表随失效重读，点的那一项一直转到重读完、当前标记挪过去为止。
// - 外置登录：服务器允许上传披风时选择 64x32 的 PNG 做成草稿再上传，清除披风先二次确认；不允许时整区置灰并写明原因。
//   拖放归皮肤，披风只经「选择图片」。
// 成功后弹通知、弹窗留着，立绘按失效重取的皮肤信息换上新披风。闸内续期要重新登录、微软应用未获批准、缺 client_id
// 三种结局交给弹窗（关弹窗、与换皮肤同样分流）；其余失败写在本区下方。进行中的状态在状态层，弹窗关掉再打开仍按进行中禁用。
// 限流冷却与换皮肤共用一格，剩余秒数由弹窗算好传进来，原因文案同皮肤。
//
// 状态在 useCapeSection 里、由弹窗调用：Modal 只在自己重渲染时量布局（layoutKey），本区变高变矮要经弹窗这一层才接得住。

import { useIsPresent } from "framer-motion";
import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { CapeSwatch } from "../../art/skin/CapeSwatch";
import { Spinner } from "../../art/Spinner";
import type { Account } from "../../domain/adapt";
import { useLoadingGate, type LoadingView } from "../../lib/loading-gate";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError, errorDetail } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import { useOwnedCapes, type OwnedCapeDto } from "../../state/queries/capes";
import type { ResourceResult } from "../../state/resource";
import {
  changeCape,
  prepareCapeDraft,
  skinFileRejectionOf,
  useCapeChanging,
  type AccountProblem,
  type CapeChangeDto,
  type CapeChangeRequest,
  type CapeDraftDto,
} from "../../state/skin-change";
import type { LauncherActions } from "../../state/store";
import { Appear } from "../../ui/Appear";
import { Button, GlyphSlot, softDisabledProps } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Loadable } from "../../ui/Loadable";
import { SectionTitle } from "../../ui/SectionTitle";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Tooltip } from "../../ui/Tooltip";
import styles from "./CapeSection.module.css";
import { CAPE_COPY, SKIN_COPY } from "./copy";

/** 外置登录账户能否上传披风：弹窗打开时问的 skin_upload_options。正版账户不看它。 */
export type CapeUploadOptions = { status: "loading" } | { status: "error" } | { status: "ready"; cape: boolean };

export interface CapeSectionInput {
  /** 微软或外置登录账户；离线账户进不了弹窗。 */
  account: Account;
  upload: CapeUploadOptions;
  online: boolean;
  /** 限流冷却剩余的整秒数；没有冷却为 null。与换皮肤共用。 */
  cooldown: number | null;
  /** 闸内续期要重新登录、微软应用未获批准、缺 client_id：弹窗关掉自己并分流。结果回来时弹窗已关也会调用。 */
  onAccountProblem(problem: AccountProblem): void;
}

/** 列表里「不显示披风」那一项的键。披风 id 是档案给的 UUID，不会与它相同。 */
const NO_CAPE = "none";

/** 列表里的一项：一件拥有的披风，或「不显示披风」。 */
export interface CapeTile {
  /** 披风 id；「不显示披风」为 NO_CAPE。 */
  key: string;
  label: string;
  /** 小图：远程披风的缓存键；none 为「不显示披风」，blank 为预览图没下下来。 */
  swatch: { kind: "cape"; sha1: string } | { kind: "none" } | { kind: "blank" };
  active: boolean;
  /** 点了它、请求还在路上或列表还在重读。 */
  loading: boolean;
  /** 此刻不能点的原因。 */
  reason: string | undefined;
}

interface Failure {
  title: string;
  error: unknown;
}

interface MicrosoftView {
  kind: "microsoft";
  view: LoadingView;
  owned: ResourceResult<OwnedCapeDto[]>;
  tiles: CapeTile[];
  select(key: string): void;
}

interface AuthlibView {
  kind: "authlib";
  server: string;
  blocked: boolean;
  draft: CapeDraftDto | null;
  hint: string;
  fileProblem: boolean;
  preparing: boolean;
  uploading: boolean;
  clearing: boolean;
  pickReason: string | undefined;
  uploadReason: string | undefined;
  clearReason: string | undefined;
  pick(): void;
  upload(): void;
  clear(): void;
}

export interface CapeSectionState {
  variant: MicrosoftView | AuthlibView;
  failure: Failure | null;
  copyFailure(): void;
  /** 本区高度的签名：交给弹窗并进 layoutKey，只放会改变本区高度的东西。 */
  layout: string;
}

/** 几条禁用原因按先后取第一条。 */
function firstReason(...reasons: (string | undefined)[]): string | undefined {
  return reasons.find((reason) => reason !== undefined);
}

/** 外置登录账户必有服务器名（适配层已校验），这里再取一次是为了让类型收窄。 */
function serverOf(account: Account): string {
  if (account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少服务器名`);
  return account.authServer;
}

/** 图片本身不能用时写在选择区旁的原因；别的失败为 null，交给外层统一报错。原因与皮肤同一套，尺寸按披风说。 */
export function capeFileProblem(error: unknown): string | null {
  const rejection = skinFileRejectionOf(error);
  if (rejection === null) return null;
  return rejection.reason === "bad_size" ? CAPE_COPY.fileError.bad_size(rejection.width, rejection.height) : CAPE_COPY.fileError[rejection.reason];
}

function tileKeyOf(request: CapeChangeRequest): string | null {
  switch (request.kind) {
    case "show":
      return request.capeId;
    case "hide":
      return NO_CAPE;
    case "upload":
    case "clear":
      return null;
  }
}

function failureTitle(request: CapeChangeRequest): string {
  switch (request.kind) {
    case "show":
    case "hide":
      return CAPE_COPY.changeFailed;
    case "upload":
      return CAPE_COPY.uploadFailed;
    case "clear":
      return CAPE_COPY.clearFailed;
  }
}

function doneCopy(request: CapeChangeRequest): { title: string; body: string } {
  switch (request.kind) {
    case "show":
    case "upload":
      return CAPE_COPY.changed;
    case "hide":
      return CAPE_COPY.hidden;
    case "clear":
      return CAPE_COPY.cleared;
  }
}

/** 换好之后的通知。账户在等回音期间被删时改弹说明；读回的档案还是旧披风时另弹一条说明。 */
function announce(actions: LauncherActions, account: Pick<Account, "name">, request: CapeChangeRequest, change: CapeChangeDto): void {
  const done = doneCopy(request);
  if (change.notes.includes("account_removed")) {
    actions.toast("info", done.title, SKIN_COPY.accountRemoved(account.name));
    return;
  }
  actions.toast("success", done.title, done.body);
  if (change.notes.includes("stale")) actions.toast("info", CAPE_COPY.stale.title, CAPE_COPY.stale.body);
}

/** 拥有的披风排成列表，末尾是「不显示披风」；一件都没有时为空，界面只写一句说明。 */
function tilesOf(owned: readonly OwnedCapeDto[], loadingKey: string | null, reasonFor: (key: string) => string | undefined): CapeTile[] {
  if (owned.length === 0) return [];
  const tile = (key: string, label: string, swatch: CapeTile["swatch"], active: boolean): CapeTile => ({
    key,
    label,
    swatch,
    active,
    loading: key === loadingKey,
    reason: key === loadingKey ? undefined : reasonFor(key),
  });
  return [
    ...owned.map((cape) => tile(cape.id, cape.alias ?? CAPE_COPY.unnamed, cape.preview === null ? { kind: "blank" } : { kind: "cape", sha1: cape.preview.sha1 }, cape.active)),
    tile(NO_CAPE, CAPE_COPY.hide, { kind: "none" }, !owned.some((cape) => cape.active)),
  ];
}

export function useCapeSection({ account, upload, online, cooldown, onAccountProblem }: CapeSectionInput): CapeSectionState {
  const { pickFile, confirm, copyText } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const microsoft = account.kind === "microsoft";
  const owned = useOwnedCapes(microsoft ? account.uuid : null);
  const gate = useLoadingGate(microsoft && owned.status === "loading");
  const changing = useCapeChanging().has(account.uuid);
  const [pending, setPending] = useState<CapeChangeRequest | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  // 换好之后列表还在重读：点的那一项接着转，等当前标记挪过去再停，中间不先停、再看到标记还在旧的一项上
  const [settling, setSettling] = useState<string | null>(null);
  if (settling !== null && !(owned.status === "ready" && owned.refreshing)) setSettling(null);
  const [draft, setDraft] = useState<CapeDraftDto | null>(null);
  const [fileProblem, setFileProblem] = useState<string | null>(null);
  const [preparing, setPreparing] = useState(false);
  // 判忙不能只看 state：同一批事件里的第二次点击还读不到 setState 之后的值，写请求会发两次
  const picking = useRef(false);
  const submitting = useRef(false);
  // 结果回来时弹窗是否还开着：已在退场的不再往原位写
  const present = useIsPresent();
  const presentNow = useRef(present);
  useLayoutEffect(() => {
    presentNow.current = present;
  }, [present]);

  const busy = changing || pending !== null;
  const offlineReason = online ? undefined : CAPE_COPY.needsNetwork;
  const cooldownReason = cooldown === null ? undefined : SKIN_COPY.cooldown(cooldown);

  const submit = (request: CapeChangeRequest) => {
    if (submitting.current) return;
    submitting.current = true;
    const title = failureTitle(request);
    setPending(request);
    setFailure(null);
    void run(async () => {
      try {
        const outcome = await changeCape(account.uuid, request).then(
          (result) => ({ ok: true as const, result }),
          (error: unknown) => {
            // 弹窗已关：原位没有地方写，交给外层统一报错
            if (!presentNow.current) throw error;
            return { ok: false as const, error };
          },
        );
        // 失败时草稿不动，稍后可以直接再传；限流时状态层已记下冷却，写操作等到冷却结束
        if (!outcome.ok) {
          setFailure({ title, error: outcome.error });
          return;
        }
        const { result } = outcome;
        if (result.kind !== "changed") {
          onAccountProblem(result.kind);
          return;
        }
        if (request.kind === "upload") {
          // 只清传上去的那张：上传途中可能又选了一张新图，那张还没传，不能跟着清掉
          const uploaded = request.draftKey;
          setDraft((current) => (current?.key === uploaded ? null : current));
        }
        setSettling(tileKeyOf(request));
        announce(actions, account, request, result.change);
      } finally {
        submitting.current = false;
        setPending(null);
      }
    }, title);
  };

  const copyFailure = () => {
    if (failure === null) throw new Error("没有失败时不能复制错误信息");
    void copyText(errorDetail(failure.error));
  };

  const failureLayout = failure === null ? "" : `${failure.title}\n${describeError(failure.error)}`;

  if (microsoft) {
    const loadingKey = (pending === null ? null : tileKeyOf(pending)) ?? settling;
    const reasonFor = () => firstReason(offlineReason, cooldownReason, busy || settling !== null ? CAPE_COPY.busy : undefined);
    const tiles = owned.status === "ready" ? tilesOf(owned.data, loadingKey, reasonFor) : [];
    const select = (key: string) => {
      const tile = tiles.find((t) => t.key === key);
      if (tile === undefined) throw new Error(`披风列表里没有 ${key}`);
      // 点当前那一项不发请求：它已经是这样了
      if (tile.active) return;
      submit(key === NO_CAPE ? { kind: "hide" } : { kind: "show", capeId: key });
    };
    const shape = gate.view !== "content" ? "loading" : owned.status === "error" ? "error" : `ready:${tiles.length}`;
    return {
      variant: { kind: "microsoft", view: gate.view, owned, tiles, select },
      failure,
      copyFailure,
      layout: `microsoft:${shape}\n${failureLayout}`,
    };
  }

  const server = serverOf(account);
  const blocked = upload.status === "ready" && !upload.cape;
  const blockedReason = blocked ? CAPE_COPY.notAllowedReason(server) : undefined;
  const optionsReason = upload.status === "loading" ? SKIN_COPY.checking : upload.status === "error" ? CAPE_COPY.optionsFailed : undefined;
  const hint = fileProblem === null ? CAPE_COPY.pickHint : fileProblem;

  /** 把一张本机图片做成草稿。图片本身不能用时原因写在选择按钮旁，别的失败交给外层统一报错。 */
  const prepare = (path: string) =>
    run(async () => {
      const outcome = await prepareCapeDraft(path).then(
        (prepared) => ({ ok: true as const, prepared }),
        (error: unknown) => {
          const problem = capeFileProblem(error);
          if (problem === null || !presentNow.current) throw error;
          return { ok: false as const, problem };
        },
      );
      // 新选的图片不能用时不留上一张：小图与旁边的原因说的都是这一次选的
      if (!outcome.ok) {
        setDraft(null);
        setFileProblem(outcome.problem);
        return;
      }
      setFileProblem(null);
      setDraft(outcome.prepared);
    }, CAPE_COPY.prepareFailed);

  const pick = async () => {
    if (picking.current) return;
    picking.current = true;
    setPreparing(true);
    try {
      const picked = await run(() => pickFile("cape"), SKIN_COPY.pickDialogFailed);
      if (picked.ok && picked.value !== null) await prepare(picked.value);
    } finally {
      picking.current = false;
      setPreparing(false);
    }
  };

  const uploadDraft = () => {
    if (draft === null) throw new Error("没有草稿时不能上传披风");
    submit({ kind: "upload", draftKey: draft.key });
  };

  const clear = () =>
    void confirm({ title: CAPE_COPY.clearConfirm.title, body: CAPE_COPY.clearConfirm.body, confirmLabel: CAPE_COPY.clearConfirm.confirmLabel }).then((ok) => {
      if (ok) submit({ kind: "clear" });
    });

  return {
    variant: {
      kind: "authlib",
      server,
      blocked,
      draft,
      hint,
      fileProblem: fileProblem !== null,
      preparing,
      uploading: pending?.kind === "upload",
      clearing: pending?.kind === "clear",
      pickReason: firstReason(blockedReason, busy ? CAPE_COPY.busy : undefined),
      uploadReason: firstReason(
        offlineReason,
        blockedReason,
        optionsReason,
        cooldownReason,
        busy && pending?.kind !== "upload" ? CAPE_COPY.busy : undefined,
        draft === null ? CAPE_COPY.noDraft : undefined,
      ),
      clearReason: firstReason(offlineReason, blockedReason, optionsReason, cooldownReason, busy && pending?.kind !== "clear" ? CAPE_COPY.busy : undefined),
      pick: () => void pick(),
      upload: uploadDraft,
      clear,
    },
    failure,
    copyFailure,
    layout: `authlib:${blocked ? "blocked" : ""}:${hint}\n${failureLayout}`,
  };
}

export function CapeSection({ state }: { state: CapeSectionState }) {
  const titleId = useId();
  const { variant, failure } = state;
  // 只在有得选时写：外置登录选图之后还要点「上传披风」，一件都没有时也没有可选的
  const instant = variant.kind === "microsoft" && variant.tiles.length > 0;
  return (
    <section className={styles.section} aria-labelledby={titleId}>
      <SectionTitle level={3} id={titleId} hint={instant ? CAPE_COPY.instantHint : undefined}>
        {CAPE_COPY.title}
      </SectionTitle>
      {variant.kind === "microsoft" ? <OwnedCapes view={variant} /> : <CapeUpload view={variant} />}
      <Appear>
        {failure !== null && (
          <Callout
            key="failure"
            tone="danger"
            announce
            fullText
            action={
              <Button variant="ghost" size="sm" icon="copy" onClick={state.copyFailure}>
                {CAPE_COPY.copyError}
              </Button>
            }
          >
            <span className={styles.failureTitle}>{failure.title}</span>
            <span className={styles.failureDetail}>{describeError(failure.error)}</span>
          </Callout>
        )}
      </Appear>
    </section>
  );
}

function OwnedCapes({ view }: { view: MicrosoftView }) {
  const { owned } = view;
  return (
    <Loadable view={view.view} skeleton={<TilesSkeleton />}>
      {() => {
        if (owned.status === "error") {
          return (
            <Callout
              tone="danger"
              fullText
              action={
                <Button variant="ghost" size="sm" onClick={owned.reload}>
                  {CAPE_COPY.retry}
                </Button>
              }
            >
              <span className={styles.failureTitle}>{CAPE_COPY.listFailed}</span>
              <span className={styles.failureDetail}>{describeError(owned.error)}</span>
            </Callout>
          );
        }
        if (view.tiles.length === 0) return <p className={styles.empty}>{CAPE_COPY.empty}</p>;
        return (
          <ul className={styles.tiles} aria-label={CAPE_COPY.title}>
            {view.tiles.map((tile) => (
              <li key={tile.key} className={styles.tileCell}>
                <TileButton tile={tile} onSelect={() => view.select(tile.key)} />
              </li>
            ))}
          </ul>
        );
      }}
    </Loadable>
  );
}

/** 读列表时的占位：两格，与一件披风加「不显示披风」同高。 */
function TilesSkeleton() {
  return (
    <ul className={styles.tiles} aria-hidden="true">
      <li className={styles.tileCell}>
        <Skeleton shape="block" width="100%" height="100%" radius="md" />
      </li>
      <li className={styles.tileCell}>
        <Skeleton shape="block" width="100%" height="100%" radius="md" />
      </li>
    </ul>
  );
}

function tileSwatch(swatch: CapeTile["swatch"]): ReactNode {
  switch (swatch.kind) {
    case "cape":
      return <CapeSwatch source={swatch} scale={3} />;
    case "none":
      return (
        <span className={styles.blank} aria-hidden="true">
          <Icon name="x" size={16} />
        </span>
      );
    case "blank":
      return <span className={styles.blank} aria-hidden="true" />;
  }
}

/**
 * 列表里的一项。当前那一项用 aria-current 表明，角上的「当前」只是看的；进行中的那一项角上转着加载指示。
 * 不能点时保持可聚焦，悬停与聚焦显示原因，与按钮的带原因禁用同一套。
 */
function TileButton({ tile, onSelect }: { tile: CapeTile; onSelect(): void }) {
  const guard = softDisabledProps(tile.loading || tile.reason !== undefined, onSelect);
  return (
    <Tooltip content={tile.reason} disabled={tile.reason === undefined}>
      <button
        type="button"
        className={styles.tile}
        data-active={tile.active || undefined}
        data-disabled={tile.reason !== undefined || undefined}
        aria-current={tile.active || undefined}
        aria-busy={tile.loading || undefined}
        aria-disabled={guard["aria-disabled"]}
        onClick={guard.onClick}
      >
        {tileSwatch(tile.swatch)}
        <span className={styles.name}>{tile.label}</span>
        <span className={styles.currentTag} aria-hidden="true">
          <Tag size="sm" tone="accent">
            {CAPE_COPY.current}
          </Tag>
        </span>
        <GlyphSlot glyph={tile.loading ? "spinner" : null} enter="tap" className={styles.spinner}>
          {tile.loading && <Spinner size={16} decorative />}
        </GlyphSlot>
      </button>
    </Tooltip>
  );
}

function CapeUpload({ view }: { view: AuthlibView }) {
  return (
    <>
      <Appear>
        {view.blocked && (
          <Callout key="blocked" tone="warn">
            {CAPE_COPY.notAllowed(view.server)}
          </Callout>
        )}
      </Appear>
      <div className={styles.upload} data-blocked={view.blocked || undefined}>
        <span className={styles.draftSlot}>
          {view.draft === null ? <span className={styles.blank} /> : <CapeSwatch source={{ kind: "draft", key: view.draft.key }} scale={4} label={CAPE_COPY.draftLabel} />}
        </span>
        <div className={styles.controls}>
          <div className={styles.row}>
            <Button icon="image" loading={view.preparing} disabledReason={view.pickReason} onClick={view.pick}>
              {CAPE_COPY.pick}
            </Button>
            <p className={styles.hint} data-tone={view.fileProblem ? "danger" : undefined} aria-live="polite">
              {view.hint}
            </p>
          </div>
          <div className={styles.row}>
            <Button icon="upload" loading={view.uploading} disabledReason={view.uploadReason} onClick={view.upload}>
              {CAPE_COPY.upload}
            </Button>
            <Button variant="ghost" icon="trash" loading={view.clearing} disabledReason={view.clearReason} onClick={view.clear}>
              {CAPE_COPY.clear}
            </Button>
          </div>
        </div>
      </div>
    </>
  );
}
