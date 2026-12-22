import {
  ACTION_ERROR,
  APP_NOT_APPROVED,
  DEVICE_CODE_TIMEOUT_CODE,
  FOREIGN_TASK_TEXT,
  LOADER_NAME,
  MSA_CLIENT_ID_MISSING,
  TOAST_COPY,
} from "../../copy/flows";
import { accountFromDto, authServerFromDto, authlibProfileFromDto, settingsPatchToConfig, type Account } from "../../domain/adapt";
import { SIDEBAR_PIN_LIMIT, DEVICE_CODE_FETCH_TIMEOUT_MS } from "../../domain/limits";
import { instanceNameError, validateOfflineName } from "../../domain/rules";
import * as accountsIpc from "../../ipc/accounts";
import * as configIpc from "../../ipc/config";
import { isCancelled, isIpcError } from "../../ipc/errors";
import * as foreignIpc from "../../ipc/foreign";
import * as javaIpc from "../../ipc/java";
import { completeFirstRun, listPinnedServers, setPinnedServerInstance, setPinnedServers } from "../../ipc/system";
import { describeError } from "../errors";
import { MANUAL_LOGIN, type DeviceLogin, type LoginIntent, type LoginState } from "../login";
import { MODPACK_SUMMARY_RESOURCE } from "../queries/discover";
import { LAUNCHER_SETTINGS_RESOURCE } from "../queries/foreign";
import { GLOBAL_SCREENSHOTS_RESOURCE } from "../queries/resource-hub";
import { invalidate as invalidateResources } from "../resource";
import { detachInstanceToasts, dismissToast, pauseToasts, resumeToasts } from "../toasts";
import type { LauncherActions } from "./types";
import { GAME_DIR_SCOPED_RESOURCES } from "./instance-state";
import type { StoreRuntime } from "./runtime";

/** refresh_account 判定凭据失效、只能重新登录时的错误码（petalfall-auth 的变体名）。 */
const RELOGIN_REQUIRED_CODE = "ReloginRequired";
const APP_NOT_APPROVED_CODE = "AppNotApproved";
const MSA_CLIENT_ID_MISSING_CODE = "MsaClientIdMissing";

/** 账户列表与当前账户对不上时最多连读几次。只有另一路的增删恰好夹在两条读命令之间才会对不上，重读一次就该对上。 */
const ACCOUNT_READ_ATTEMPTS = 3;

export function createAccountSettings(store: StoreRuntime) {
  /** 账户读取的发出序号与已采纳的最晚序号（见 fetchAccounts）。 */
  let accountsIssued = 0;
  let accountsApplied = 0;
  /** 固定服务器的读改写排成一条链：两次切换并发时，后一次要等前一次写完再读，否则先写的那台会被后写的覆盖。 */
  let serverPinChain: Promise<void> = Promise.resolve();

  /**
   * 读账户列表与当前账户。两条命令各自进后端的账户库锁，中间夹着另一路的增删时，读出的当前账户可能不在读出的列表里
   * （activeAccount 据此抛错，账户页与标题栏渲染失败）：对不上就重读，连着几次都对不上才报错。几处会同时发起读取
   * （启动加载、账户动作落定），先发出的那次可能后回来，所以与实例重扫一样只采纳比已采纳的那次更晚发出的结果。
   */
  async function fetchAccounts(): Promise<void> {
    const seq = ++accountsIssued;
    for (let attempt = 1; ; attempt += 1) {
      const [list, current] = await Promise.all([accountsIpc.listAccounts(), accountsIpc.currentAccount()]);
      if (current === null || list.some((a) => a.uuid === current.uuid)) {
        if (seq > accountsApplied) {
          accountsApplied = seq;
          store.set({ accounts: list.map(accountFromDto), currentAccountId: current === null ? null : current.uuid });
        }
        return;
      }
      if (attempt === ACCOUNT_READ_ATTEMPTS) throw new Error(`当前账户 ${current.uuid} 不在账户列表里，连读 ${ACCOUNT_READ_ATTEMPTS} 次都对不上`);
    }
  }

  function currentAccount(): Account | null {
    const id = store.raw.currentAccountId;
    if (id === null) return null;
    const account = store.raw.accounts.find((a) => a.uuid === id);
    if (account === undefined) throw new Error(`当前账户 ${id} 不在账户列表里`);
    return account;
  }

  // ---------------------------------------------------------------- 登录内部

  function clearDeviceTimer(): void {
    if (store.deviceTimer !== null) clearTimeout(store.deviceTimer);
    store.deviceTimer = null;
  }

  function loginIntent(kind: LoginState["kind"]): LoginIntent {
    const login = store.raw.login;
    return login !== null && login.kind === kind ? login.intent : MANUAL_LOGIN;
  }

  /**
   * 登录或添加账户成功后关掉对应弹窗并发通知；由启动拦截触发的，通知正文改为「正在启动」并继续这次启动。
   * 只关同一种登录的弹窗：从向导等别处直接添加账户时，不误关此刻开着的其他登录弹窗。
   * 接着的启动不并进添加动作：添加在这里就已做完，调用方等启动回来的话，启动的失败会按「无法添加离线账户」这类标题报，
   * 与账户已经加上的事实相反。所以启动转到后台，失败按启动自己的标题报。
   */
  function afterAccountAdded(kind: LoginState["kind"], intent: LoginIntent, toast: { title: string; body?: string }): void {
    if (store.raw.login !== null && store.raw.login.kind === kind) store.set({ login: null });
    if (intent.kind === "launch") {
      store.pushToast("success", toast.title, TOAST_COPY.continuingLaunch(intent.instanceId));
      store.background(ACTION_ERROR.launch(intent.instanceId), store.launch.requestLaunch(intent.instanceId, intent.quickPlay));
      return;
    }
    store.pushToast("success", toast.title, toast.body);
  }

  /**
   * 固定服务器的读改写排成一条链串行执行，写成功后让服务器查询失效。链只负责排队：这一次的失败经返回的 Promise
   * 照常抛给调用方，不挡后面排着的写入。
   */
  async function queueServerPins(write: () => Promise<unknown>): Promise<void> {
    const run = serverPinChain.then(async () => {
      await write();
      invalidateResources("servers");
    });
    serverPinChain = run.then(
      () => undefined,
      () => undefined,
    );
    await run;
  }

  function afterAuthlib(account: Account): void {
    if (account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少服务器名`);
    invalidateResources(`skin:${account.uuid}`);
    const copy = TOAST_COPY.authlibAdded(account.name, account.authServer);
    afterAccountAdded("authlib", loginIntent("authlib"), copy);
  }

  return {
    fetchAccounts,
    currentAccount,
    clearDeviceTimer,
    loginIntent,
    afterAccountAdded,
    queueServerPins,
    afterAuthlib,
  };
}

export function createAccountActions(store: StoreRuntime) {
  let loginGen = 0;

  const actions = {
    toast(tone, title, body, opts) {
      return store.pushToast(tone, title, body, opts?.action);
    },
    dismissToast(id) {
      store.set({ toasts: dismissToast(store.raw.toasts, id) });
    },
    pauseToasts(reason) {
      store.set({ toasts: pauseToasts(store.raw.toasts, reason, Date.now()) });
    },
    resumeToasts(reason) {
      store.set({ toasts: resumeToasts(store.raw.toasts, reason, Date.now()) });
    },

    // ---- 账户与登录
    async selectAccount(uuid) {
      await accountsIpc.setCurrentAccount(uuid);
      await store.account.fetchAccounts();
    },
    async removeAccount(uuid) {
      const account = store.raw.accounts.find((a) => a.uuid === uuid);
      if (account === undefined) throw new Error(`账户 ${uuid} 不存在`);
      await accountsIpc.removeAccount(uuid);
      await store.account.fetchAccounts();
      store.pushToast("info", TOAST_COPY.accountDeleted(account.name));
    },
    async refreshAccount(uuid) {
      const outcome = await accountsIpc.refreshAccount(uuid).then(
        () => "refreshed" as const,
        (error: unknown) => {
          if (isIpcError(error) && error.code === RELOGIN_REQUIRED_CODE) return "expired" as const;
          if (isIpcError(error) && error.code === APP_NOT_APPROVED_CODE) return "not_approved" as const;
          if (isIpcError(error) && error.code === MSA_CLIENT_ID_MISSING_CODE) return "no_client_id" as const;
          throw error;
        },
      );
      await store.account.fetchAccounts();
      if (outcome === "refreshed") invalidateResources(`skin:${uuid}`);
      // 通用错误通知只有后端原文，玩家看不到换 client_id 的入口
      if (outcome === "not_approved") store.pushToast("error", APP_NOT_APPROVED.title, APP_NOT_APPROVED.toastBody, { label: APP_NOT_APPROVED.fixLabel, to: { page: "settings", section: "general" } });
      if (outcome === "no_client_id") store.pushToast("error", MSA_CLIENT_ID_MISSING.title, MSA_CLIENT_ID_MISSING.toastBody, { label: MSA_CLIENT_ID_MISSING.fixLabel, to: { page: "settings", section: "general" } });
      return outcome;
    },
    async addOfflineAccount(name) {
      const check = validateOfflineName(name, store.raw.accounts.map((a) => a.name));
      if (check.level === "error") throw new Error(check.message);
      const account = accountFromDto(await accountsIpc.createOfflineAccount(name));
      await store.account.fetchAccounts();
      store.account.afterAccountAdded("offline", store.account.loginIntent("offline"), { title: TOAST_COPY.offlineAdded(account.name) });
      return account;
    },
    async openLogin(kind, intent = MANUAL_LOGIN): Promise<void> {
      if (kind === "microsoft") return actions.startMicrosoftLogin(intent);
      // 从设备码弹窗换到别的登录方式（「改用离线账户」）：先停掉后端还在轮询的微软登录
      if (store.raw.login !== null && store.raw.login.kind === "microsoft") await actions.closeMicrosoftLogin();
      if (kind === "offline") store.set({ login: { kind, intent } });
      else store.set({ login: { kind, intent, prefill: null, dropped: null } });
    },
    async openAuthlibServer(serverUrl) {
      if (store.raw.login !== null && store.raw.login.kind === "microsoft") await actions.closeMicrosoftLogin();
      store.set({ login: { kind: "authlib", intent: MANUAL_LOGIN, prefill: null, dropped: serverUrl } });
    },
    async closeLogin(): Promise<void> {
      const login = store.raw.login;
      if (login !== null && login.kind === "microsoft") return actions.closeMicrosoftLogin();
      store.set({ login: null });
    },
    async startMicrosoftLogin(intent = MANUAL_LOGIN) {
      const gen = ++loginGen;
      store.account.clearDeviceTimer();
      store.set({ login: { kind: "microsoft", intent, device: { status: "requesting", startedAt: Date.now() } } });
      store.deviceTimer = setTimeout(() => {
        store.deviceTimer = null;
        const login = store.raw.login;
        if (gen !== loginGen || login === null || login.kind !== "microsoft" || login.device.status !== "requesting") return;
        // 让这一次登录作废，再请后端停掉它：它随后以 cancelled 返回时按过期的一代丢弃
        loginGen += 1;
        store.set({
          login: {
            ...login,
            device: { status: "failed", code: DEVICE_CODE_TIMEOUT_CODE, message: store.deviceTimeoutMessage(), detail: null },
          },
        });
        store.background(ACTION_ERROR.cancelLogin, accountsIpc.cancelMicrosoftLogin());
      }, DEVICE_CODE_FETCH_TIMEOUT_MS);
      const existing = new Set(store.raw.accounts.map((a) => a.uuid));
      await accountsIpc.microsoftLogin().then(
        async (dto) => {
          if (gen !== loginGen) return;
          store.account.clearDeviceTimer();
          const account = accountFromDto(dto);
          await store.account.fetchAccounts();
          invalidateResources(`skin:${account.uuid}`);
          const login = store.raw.login;
          if (gen !== loginGen || login === null || login.kind !== "microsoft") return;
          if (login.intent.kind === "launch") {
            store.account.afterAccountAdded("microsoft", login.intent, { title: TOAST_COPY.loggedIn(account.name) });
            return;
          }
          store.set({ login: { ...login, device: { status: "success", account, updated: existing.has(account.uuid) } } });
        },
        (error: unknown) => {
          if (gen !== loginGen) return;
          store.account.clearDeviceTimer();
          store.net.reportFailure(error);
          if (isCancelled(error)) {
            store.set({ login: null });
            return;
          }
          const login = store.raw.login;
          if (login === null || login.kind !== "microsoft") throw error;
          const failed: DeviceLogin = isIpcError(error)
            ? { status: "failed", code: error.code, message: error.message, detail: error.detail }
            : { status: "failed", code: "unknown", message: describeError(error), detail: null };
          store.set({ login: { ...login, device: failed } });
        },
      );
    },
    async closeMicrosoftLogin() {
      const login = store.raw.login;
      loginGen += 1;
      store.account.clearDeviceTimer();
      store.set({ login: null });
      const pending = login !== null && login.kind === "microsoft" && (login.device.status === "requesting" || login.device.status === "waiting");
      if (pending) await accountsIpc.cancelMicrosoftLogin();
    },
    async probeAuthServer(url) {
      return authServerFromDto(await accountsIpc.probeAuthServer(url));
    },
    async authlibLogin(serverUrl, username, password) {
      const result = await accountsIpc.authlibLogin(serverUrl, username, password);
      if (result.status === "select_profile") {
        return { status: "select_profile", pendingId: result.pending_id, serverName: result.server_name, profiles: result.profiles.map(authlibProfileFromDto) };
      }
      const account = accountFromDto(result.account);
      await store.account.fetchAccounts();
      store.account.afterAuthlib(account);
      return { status: "logged_in", account };
    },
    async selectAuthlibProfile(pendingId, profileUuid) {
      const account = accountFromDto(await accountsIpc.selectAuthlibProfile(pendingId, profileUuid));
      await store.account.fetchAccounts();
      store.account.afterAuthlib(account);
      return account;
    },
    async relogin(accountUuid, intent): Promise<void> {
      const account = store.raw.accounts.find((a) => a.uuid === accountUuid);
      if (account === undefined) throw new Error(`账户 ${accountUuid} 不存在`);
      if (account.kind === "microsoft") return actions.startMicrosoftLogin(intent);
      if (account.kind === "authlib") {
        if (account.serverUrl === null || account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少验证服务器`);
        store.set({ login: { kind: "authlib", intent, prefill: { serverUrl: account.serverUrl, serverName: account.authServer, username: account.username }, dropped: null } });
        return;
      }
      throw new Error("离线账户没有登录状态，不需要重新登录");
    },
  } satisfies Partial<LauncherActions>;
  return actions;
}

export function createSettingsActions(store: StoreRuntime) {
  /** 首次启动向导的第一步已经提交（后端已记下向导完成）。 */
  let firstRunCommitted = false;

  return {
    // ---- 设置
    async updateSettings(patch) {
      await configIpc.updateConfig(settingsPatchToConfig(patch));
      // 实例页与新建确认步经默认设置的查询读这一项（template_info 的 enabled），不读配置
      if ("newInstanceTemplate" in patch) invalidateResources("template");
      // 平台整合包的摘要按这个开关决定本体受限时报不报 distribution_blocked：缓存里的是切换前的结论
      if ("downloadRestrictedCurseforgeFiles" in patch) invalidateResources(MODPACK_SUMMARY_RESOURCE);
      if ("sharedScreenshots" in patch) {
        invalidateResources(GLOBAL_SCREENSHOTS_RESOURCE);
        invalidateResources("screenshots");
      }
      if ("isolationPolicy" in patch) {
        // 跟随全局的实例随档位换工作目录，列表里的隔离生效值与 Mod、存档数也跟着变。设置已经保存，重扫失败不算保存失败
        const following = store.getState().instances.filter((i) => i.isolationSetting === "follow_global");
        store.instances.workingDirsChanged(following.map((i) => i.id));
        store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
      }
      await store.fetchSettings();
    },
    async addJavaPath(path) {
      const java = await javaIpc.addJavaPath(path);
      invalidateResources("java");
      await store.fetchSettings();
      return java;
    },
    async removeJavaPath(path) {
      const result = await javaIpc.removeJavaPath(path);
      invalidateResources("java");
      await store.fetchSettings();
      return result;
    },
    async switchToDedicatedGpu(javaPath) {
      await javaIpc.switchToDedicatedGpu(javaPath);
      await store.fetchSettings();
    },
    async setGameDirectory(path) {
      await configIpc.setGameDirectory(path);
      store.set((raw) => ({ toasts: detachInstanceToasts(raw.toasts) }));
      for (const prefix of GAME_DIR_SCOPED_RESOURCES) invalidateResources(prefix);
      await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
    },
    async commitFirstRun(gameDir, extraDirectories) {
      await completeFirstRun(gameDir, extraDirectories);
      firstRunCommitted = true;
      await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
    },
    finishFirstRun() {
      if (!firstRunCommitted) throw new Error("首次启动向导的第一步还没有提交，不能收尾");
      store.set({ firstRun: false });
    },
    async completeFirstRun(gameDir, extraDirectories) {
      await completeFirstRun(gameDir, extraDirectories);
      firstRunCommitted = true;
      store.set({ firstRun: false });
      await Promise.all([store.fetchSettings(), store.fetchInstances(), store.fetchPins()]);
    },
    async togglePinServer(server) {
      await store.account.queueServerPins(async () => {
        const current = await listPinnedServers();
        const pinned = current.some((s) => s.address === server.address);
        // 新固定的服务器还没选过加入用的实例
        await setPinnedServers(pinned ? current.filter((s) => s.address !== server.address) : [...current, { name: server.name, address: server.address, instance: null }]);
      });
    },
    async pinServer(server) {
      await store.account.queueServerPins(async () => {
        const current = await listPinnedServers();
        // 写法不同的同一台（主机大小写、省略的默认端口）由后端按地址身份去重，保留先固定的那条
        if (current.some((s) => s.address === server.address)) return;
        await setPinnedServers([...current, { name: server.name, address: server.address, instance: null }]);
      });
    },
    async setPinnedServers(servers) {
      await store.account.queueServerPins(() => setPinnedServers([...servers]));
    },
    async setPinnedServerInstance(address, instance) {
      await store.account.queueServerPins(() => setPinnedServerInstance(address, instance));
    },
    async reload(slice) {
      await store.loadSlice(slice);
    },
    // 从其他启动器导入
    async importForeignInstance(spec) {
      const nameError = instanceNameError(spec.name, store.instances.instanceIds());
      if (nameError !== null) throw new Error(nameError);
      const autoPin = store.getState().sidebarPins.length < SIDEBAR_PIN_LIMIT;
      // 任务种类沿用 modpack：任务日志按封闭集合校验种类，新种类会让旧版本整份读不了日志
      store.queue.enqueue(
        {
          kind: "modpack",
          title: FOREIGN_TASK_TEXT.title(spec.launcherName, spec.name),
          detail: FOREIGN_TASK_TEXT.detail(spec.mcVersion, LOADER_NAME[spec.loader]),
          instanceId: spec.name,
          // skipSaves 只在为真时写进任务：旧任务没有这个键，后端按假处理
          spec: { command: "import_foreign_instance", args: { source: spec.source, name: spec.name, ...(spec.skipSaves === true ? { skipSaves: true } : {}) } },
        },
        { type: "modpack", name: spec.name, cover: spec.cover, modCount: null, mcVersion: spec.mcVersion, loader: spec.loader, loaderVersion: spec.loaderVersion, autoPin },
        spec.name,
      );
      return spec.name;
    },
    async applyLauncherSettings(ids) {
      const gameDir = store.queue.currentGameDir();
      if (gameDir === null) throw new Error("还没读到当前的游戏目录，不能写入版本设置");
      let applied: string[];
      try {
        ({ applied } = await foreignIpc.applyLauncherSettings(gameDir, ids));
      } catch (error) {
        // 后端逐个写入、遇错即停并保留已落盘的实例：失败时不知道停在哪一个，提交过的实例设置、预览与实例列表一并按盘面重读
        for (const id of ids) invalidateResources(`settings:${id}`);
        store.instances.workingDirsChanged(ids);
        invalidateResources(LAUNCHER_SETTINGS_RESOURCE);
        await store.fetchInstances().catch((refreshError: unknown) => store.report(ACTION_ERROR.refreshInstances, refreshError));
        throw error;
      }
      for (const id of applied) invalidateResources(`settings:${id}`);
      // 带过来的设置里可能有版本隔离
      store.instances.workingDirsChanged(applied);
      invalidateResources(LAUNCHER_SETTINGS_RESOURCE);
      await store.fetchInstances();
      return applied;
    },
  } satisfies Partial<LauncherActions>;
}
