// 路由：界面状态，不写进 URL、不调用 window.history，历史栈由外壳自持（shell/nav.ts）。
// 类型定义放在状态层而不是外壳：通知的「查看诊断」、任务完成的「查看」都要带导航目标，状态层不能依赖外壳；
// 页面组件的 props 也要用到它，而页面只能从外壳引入 useShell / useNav / useRunner。

import type { InstanceSummary } from "../domain/adapt";
import type { PlaceRequest } from "../domain/local-files";
import type { Platform } from "../domain/types";

/** extensions（插件的面板）只在插件系统开着、有可运行的插件声明了面板时出现在标签条上。 */
export const INSTANCE_TABS = ["overview", "mods", "resources", "settings", "logs", "crash", "extensions"] as const;
export type InstanceTab = (typeof INSTANCE_TABS)[number];

/** plugins 只在含插件系统的构建（预览版与本机构建）里列出。 */
export const SETTINGS_SECTIONS = ["general", "download", "java", "game", "storage", "appearance", "plugins", "about"] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

export const RESOURCE_HUB_TABS = ["screenshots", "resourcepacks", "shaders"] as const;
export type ResourceHubTab = (typeof RESOURCE_HUB_TABS)[number];

export type DiscoverKind = "all" | "mod" | "modpack" | "resourcepack" | "shader" | "datapack" | "world";

/** 下载任务页的状态筛选：全部 / 进行中 / 已完成 / 失败与取消。 */
export type TaskFilter = "all" | "active" | "done" | "failed";

/** 从平台链接订阅进入发现页详情时的上下文：预选版本、包哈希前缀与安装后跟随方式。 */
export interface DiscoverSubscribe {
  url: string;
  versionId: string | null;
  packHash: string | null;
  follow: "auto" | "prompt";
}

export type Route =
  | { page: "home" }
  | {
      page: "library";
      /** 进页后打开订阅对话框并预填该链接；页面接手后用 replace 去掉，后退、前进不会再次打开。 */
      subscribe?: string;
    }
  | {
      page: "instance";
      id: string;
      tab: InstanceTab;
      /**
       * 进页后直接做的事：modpack-history 打开整合包卡的更新记录（整合包更新、回滚完成通知的「查看」），rename 在头图就地改名
       * （启动失败的「重命名实例」）。页面接手后用 replace 去掉它，后退、前进不会再次打开。
       */
      open?: "modpack-history" | "rename";
      /**
       * 进页后打开「放进哪个实例」的弹窗，默认放进本实例：拖进窗口的、或导入整合包时选到的存档、资源包与光影、数据包。
       * 每次都是新对象；页面接手后用 replace 去掉它，后退、前进不会再次打开。
       */
      place?: PlaceRequest;
    }
  | {
      page: "discover";
      query?: string;
      /** 进页时选中的资源类型。 */
      kind?: DiscoverKind;
      /** 进页时把「适配实例」设为该实例，详情里默认勾选它。 */
      forInstance?: string;
      /** 进页后直接打开该资源的详情弹窗。 */
      open?: { platform: Platform; projectId: string };
      /**
       * 进页后直接打开本地整合包导入弹窗，并读取这个文件（.mrpack / .zip 的完整路径）。
       * 窗口级拖放与选择文件都经它带入；页面接手后用 replace 去掉它，后退、前进不会再次打开弹窗。
       */
      importFile?: string;
      /** 经平台链接订阅进入详情时携带的上下文。 */
      subscribe?: DiscoverSubscribe;
    }
  | { page: "resources"; tab?: ResourceHubTab }
  /** filter：多个下载失败合并成一条通知时，「查看」直接切到「失败与取消」。 */
  | { page: "tasks"; filter?: TaskFilter }
  | { page: "accounts" }
  /** section 缺省等于 general。 */
  | { page: "settings"; section?: SettingsSection };

export type PageId = Route["page"];

/** 页面目录名与 page 字段一一对应：app/src/pages/<PageId>/index.tsx。 */
export const PAGE_IDS: readonly PageId[] = ["home", "library", "instance", "discover", "resources", "tasks", "accounts", "settings"];

export type RouteOf<P extends PageId> = Extract<Route, { page: P }>;

/** 页面模块默认导出的组件收到的 props。 */
export interface PageProps<P extends PageId> {
  route: RouteOf<P>;
}

export const HOME_ROUTE: Route = { page: "home" };
export const LIBRARY_ROUTE: Route = { page: "library" };

export function isPageId(value: string): value is PageId {
  return (PAGE_IDS as readonly string[]).includes(value);
}

/** 页面挂载与换页动效的 key：同一实例换 Tab、发现页换关键词、设置页换分区都不算换页。 */
export function routeKey(route: Route): string {
  return route.page === "instance" ? `instance:${route.id}` : route.page;
}

/** 路由指向的实例；不指向实例的路由为 null。discover 的 forInstance 也算：实例删了它就失效。 */
export function routeInstanceId(route: Route): string | null {
  if (route.page === "instance") return route.id;
  if (route.page === "discover" && route.forInstance !== undefined) return route.forInstance;
  return null;
}

/** 实例改名后的路由：指向旧 id 的换成新 id，别的原样返回。 */
export function renamedRoute(route: Route, from: string, to: string): Route {
  if (route.page === "instance" && route.id === from) return { ...route, id: to };
  if (route.page === "discover" && route.forInstance === from) return { ...route, forInstance: to };
  return route;
}

/** 重新导入整合包去哪：记得平台来源就直接打开那个整合包的详情，从本地文件导入的（或记录没写下来的）回到发现页的整合包。 */
export function reimportRoute(inst: Pick<InstanceSummary, "modpack">): Route {
  const pack = inst.modpack;
  if (pack !== null && pack.platform !== null && pack.projectId !== null) {
    return { page: "discover", kind: "modpack", open: { platform: pack.platform, projectId: pack.projectId } };
  }
  return { page: "discover", kind: "modpack" };
}

function sameDiscoverSubscribe(a: DiscoverSubscribe | undefined, b: DiscoverSubscribe | undefined): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  return a.url === b.url && a.versionId === b.versionId && a.packHash === b.packHash && a.follow === b.follow;
}

export function sameRoute(a: Route, b: Route): boolean {
  switch (a.page) {
    case "library":
      return b.page === "library" && a.subscribe === b.subscribe;
    case "instance":
      return b.page === "instance" && a.id === b.id && a.tab === b.tab && a.open === b.open && a.place === b.place;
    case "discover":
      return (
        b.page === "discover" &&
        a.query === b.query &&
        a.kind === b.kind &&
        a.forInstance === b.forInstance &&
        a.open?.platform === b.open?.platform &&
        a.open?.projectId === b.open?.projectId &&
        a.importFile === b.importFile &&
        sameDiscoverSubscribe(a.subscribe, b.subscribe)
      );
    case "resources":
      return b.page === "resources" && (a.tab ?? "screenshots") === (b.tab ?? "screenshots");
    case "tasks":
      return b.page === "tasks" && a.filter === b.filter;
    case "settings":
      return b.page === "settings" && (a.section ?? "general") === (b.section ?? "general");
    default:
      return a.page === b.page;
  }
}
