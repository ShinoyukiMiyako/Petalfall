// 窗口级拖放：系统把文件、皮肤站的外置登录服务器链接或平台整合包链接拖进窗口时由外壳统一接住，页面不自己监听（原生层接管了
// 整个窗口的放置目标，网页里的 dragenter / drop 拿不到文件路径，投放区只能经这里收到文件）。
//
// - 页面或弹窗登记了接收方（registerFileDrop）时，最后登记的那个独占全部文件拖放：导入弹窗的投放区据此高亮、收文件。
//   接收方只收文件，这期间拖进来的服务器链接与整合包链接不处理。
// - 没有接收方时外壳自己处理：拖进 .mrpack / .zip 显示放置提示，松开后交给外壳按内容分流（openFiles）：整合包导航到发现页的
//   本地整合包导入弹窗，存档、资源包与光影、数据包到实例页问放进哪个实例，认不出的写明原因；松开的不是这两种文件，提示只认哪两种。
// - 页面可以另外登记 .jar 接收方（registerJarDrop，实例的 Mod 页这么做；实例收不了 Mod 时停在哪个标签都登记，只用来说明原因）：
//   它不独占，只拿走拖进来的 .jar，整合包、别的文件与链接仍按这里的规则走，也和外壳一样受下面第二条限制。.jar 和 .mrpack、.zip
//   一起拖进来时 .jar 交给页面（页面此刻收不了就说明原因），.mrpack 与 .zip 照样交给外壳按内容分流。
//   没有页面收 .jar 时交给外壳选实例；未接入选择器的外壳仍提示前往 Mod 页。这时 .jar 和 .mrpack、.zip 一起拖进来，只分流后两种
//   （问放进哪里的弹窗一次只处理一类），并说明有几个 .jar 没有添加。
// - 页面同样可以登记资源包与光影的接收方（registerPackDrop，只有实例的资源页这么做）：拖进来的 .mrpack 与 .zip 照样按内容分流，
//   分流的结果是资源包与光影时直接交给它，添加到这一页的实例，不再问放进哪个实例；它此刻收不了时只说明原因。存档、数据包、
//   整合包与种类混在一起的，和别的页面一样处理。种类要松开后才认得出，拖动经过时有 .zip 就按这一页最常见的情形提示添加资源包或光影；
//   它此刻收不了时与收 .jar 的页面一样，不提示添加，按 .mrpack、.zip 提示导入：松开后别的种类照常分流。
// - 拖进外置登录服务器链接（authlib-injector:yggdrasil-server:）显示放置提示，松开后打开外置登录弹窗、
//   填好地址并自动执行「下一步」。
// - 拖进整合包链接（平台 HTTPS 网址，或自托管签名整合包的订阅链接，缺了密钥那一段的也算）显示放置提示，松开后导航到实例库并按链接种类分流。
// - 首次启动向导期间、或有浮层打开时外壳不处理也不提示：导航入口此时被挡住，与导航快捷键同一规则。

import { useCallback, useEffect, useRef, useState } from "react";
import type { Route } from "../state/route";
import type { DropContent, WindowDropEvent, WindowPort } from "./window";

/** 页面或弹窗登记的接收方：路径都是系统给出的完整路径，可能一次拖进多个文件。 */
export interface FileDropTarget {
  onEnter?(paths: readonly string[]): void;
  onLeave?(): void;
  onDrop(paths: readonly string[]): void;
}

/** 页面登记的 .jar 接收方：只会收到拖进来的文件里的 .jar。 */
export interface JarDropTarget {
  /**
   * 此刻收不了的原因；能收为 undefined。有原因时不为 .jar 显示放置提示，松开后 .jar 只说明这条原因；一起拖进来的 .mrpack、.zip
   * 照样提示并分流。
   */
  lockReason(): string | undefined;
  onDrop(paths: readonly string[]): void;
}

/** 页面登记的资源包与光影接收方：只会收到拖进来的文件里由外壳按内容认出的资源包与光影。 */
export interface PackDropTarget {
  /**
   * 此刻收不了的原因；能收为 undefined。有原因时不提示添加资源包或光影，拖进来的 .mrpack、.zip 照样提示导入并分流，松开后认出的
   * 资源包与光影只说明这条原因。
   */
  lockReason(): string | undefined;
  onDrop(paths: readonly string[]): void;
}

/** 外壳认得的文件种类：选择文件对话框的过滤与拖放的判定共用这一张表。 */
export const FILE_KINDS = {
  // 拖进窗口时 .mrpack 与 .zip 都按这一项认，种类再由后端按内容分（见 openFiles）
  modpack: { extensions: ["mrpack", "zip"] },
  // 对话框只列 .exe；限定 java.exe / javaw.exe 由后端校验，文件名过滤做不到
  java: { extensions: ["exe"] },
  // 实例卡面的背景与方块图片；后端按文件头再认一遍，扩展名只用来过滤对话框
  image: { extensions: ["png", "jpg", "jpeg", "webp"] },
  // 皮肤图片；后端按文件头再认一遍，改了扩展名的 JPEG、WebP 在那里被拦
  skin: { extensions: ["png"] },
  // 披风图片，同皮肤；只经选择文件添加，拖放归皮肤
  cape: { extensions: ["png"] },
  // 插件包，只经选择文件旁加载；拖进窗口不处理
  plugin: { extensions: ["pfplugin"] },
  // 存档压缩包，经概览的「导入存档」选择；拖进窗口的按内容分流
  world: { extensions: ["zip"] },
  // 资源包与光影包；种类由后端按内容认，文件夹形式的包经选择文件夹添加
  pack: { extensions: ["zip"] },
  // 存档里的数据包，经数据包弹窗选择文件添加；拖进窗口的按内容分流
  datapack: { extensions: ["zip"] },
} as const satisfies Record<string, { extensions: readonly string[] }>;

export type FileKind = keyof typeof FILE_KINDS;

/**
 * 拖动经过窗口时外壳显示的放置提示：要按内容分流的 .mrpack 与 .zip（import）、外置登录服务器链接、平台整合包链接或页面能收的 .jar、.zip；
 * null 为不显示。Java 只经选择文件添加，拖进来不认。
 */
export type FileDropHint = "import" | "auth_server" | "pack_link" | "mods" | "packs" | null;

export function fileExtension(path: string): string {
  const parts = path.split(/[\\/]/);
  const name = parts[parts.length - 1];
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function isFileOfKind(path: string, kind: FileKind): boolean {
  return (FILE_KINDS[kind].extensions as readonly string[]).includes(fileExtension(path));
}

/** 一次拖进的文件里要按内容分流的那些（.mrpack 与 .zip），按拖进来的顺序。 */
export function importableFiles(paths: readonly string[]): string[] {
  return paths.filter((path) => isFileOfKind(path, "modpack"));
}

function isJar(path: string): boolean {
  return fileExtension(path) === "jar";
}

function isZip(path: string): boolean {
  return fileExtension(path) === "zip";
}

/**
 * 拖进来的内容配哪种提示：有页面收 .jar 或 .zip 时它们优先。收 .jar 或 .zip 的页面此刻收不了时不为它们提示添加，一起拖进来的
 * .mrpack、.zip 松开后照样分流，按它们提示导入。其余文件里有 .mrpack 或 .zip 才提示，服务器链接与平台整合包链接总是提示。
 */
function hintFor(content: DropContent, jarTarget: JarDropTarget | undefined, packTarget: PackDropTarget | undefined, routing: FileDropRouting): FileDropHint {
  if (content.kind === "auth_server") return "auth_server";
  if (content.kind === "pack_link") return "pack_link";
  const importable = importableFiles(content.paths);
  if (jarTarget !== undefined && content.paths.some(isJar) && jarTarget.lockReason() === undefined) return "mods";
  if (packTarget !== undefined && content.paths.some(isZip) && packTarget.lockReason() === undefined) return "packs";
  if (importable.length > 0) return "import";
  if (jarTarget === undefined && content.paths.some(isJar) && routing.canPlaceJars?.()) return "mods";
  return null;
}

export interface FileDropRouting {
  /** 外壳自己处理拖放时，不可处理的时刻（首次启动向导、有浮层打开）。 */
  blocked(): boolean;
  go(route: Route): void;
  /**
   * 松开的 .mrpack 与 .zip（按拖进来的顺序）：按内容认出种类再分流，见文件头。packs 是此刻登记着的资源包与光影接收方，
   * 分流的结果是资源包与光影时交给它。
   */
  openFiles(paths: readonly string[], packs: PackDropTarget | undefined): void;
  /** 松开的文件里既没有 .mrpack、.zip，也没有 .jar。 */
  rejectUnsupported(): void;
  /** 当前页面未接管 .jar 时，外壳可提示添加并让用户选择目标实例。 */
  canPlaceJars?(): boolean;
  placeJars?(paths: string[]): void;
  /** 松开了 .jar，但当前页面和外壳都不收它。 */
  rejectJars(): void;
  /** 松开了 .jar，收它的页面此刻收不了；reason 是这个原因。 */
  rejectLockedJars(reason: string): void;
  /** 没有页面收 .jar 时它和 .mrpack、.zip 一起松开：只分流后两种，count 是没有添加的 .jar 个数。 */
  skipJars(count: number): void;
  /** 松开的是外置登录服务器链接：打开外置登录弹窗，填好这个地址并自动执行「下一步」。 */
  openAuthServer(url: string): void;
  /** 订阅失败交给外层统一处理。 */
  reportError(error: unknown): void;
}

export interface FileDropApi {
  registerFileDrop(target: FileDropTarget): () => void;
  registerJarDrop(target: JarDropTarget): () => void;
  registerPackDrop(target: PackDropTarget): () => void;
  hint: FileDropHint;
}

/** 订阅窗口的文件拖放并按上面的规则分发。routing 每次渲染都可以是新对象：存进 ref，订阅只建一次。 */
export function useFileDrop(port: WindowPort, routing: FileDropRouting): FileDropApi {
  const targets = useRef<FileDropTarget[]>([]);
  const jarTargets = useRef<JarDropTarget[]>([]);
  const packTargets = useRef<PackDropTarget[]>([]);
  const routingRef = useRef(routing);
  routingRef.current = routing;
  const [hint, setHint] = useState<FileDropHint>(null);

  const registerFileDrop = useCallback((target: FileDropTarget) => {
    targets.current.push(target);
    // 拖动途中换了接收方：外壳的提示交给对方，不再叠着显示
    setHint(null);
    return () => {
      const i = targets.current.lastIndexOf(target);
      if (i >= 0) targets.current.splice(i, 1);
    };
  }, []);

  const registerJarDrop = useCallback((target: JarDropTarget) => {
    jarTargets.current.push(target);
    return () => {
      const i = jarTargets.current.lastIndexOf(target);
      if (i >= 0) jarTargets.current.splice(i, 1);
    };
  }, []);

  const registerPackDrop = useCallback((target: PackDropTarget) => {
    packTargets.current.push(target);
    return () => {
      const i = packTargets.current.lastIndexOf(target);
      if (i >= 0) packTargets.current.splice(i, 1);
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const onEvent = (event: WindowDropEvent) => {
      const target = targets.current[targets.current.length - 1];
      if (target !== undefined) {
        setHint(null);
        if (event.type === "leave") target.onLeave?.();
        else if (event.content.kind === "files") {
          if (event.type === "enter") target.onEnter?.(event.content.paths);
          else target.onDrop(event.content.paths);
        }
        return;
      }
      const now = routingRef.current;
      const jarTarget = jarTargets.current[jarTargets.current.length - 1];
      const packTarget = packTargets.current[packTargets.current.length - 1];
      switch (event.type) {
        case "enter":
          setHint(now.blocked() ? null : hintFor(event.content, jarTarget, packTarget, now));
          return;
        case "leave":
          setHint(null);
          return;
        case "drop": {
          setHint(null);
          if (now.blocked()) return;
          const content = event.content;
          if (content.kind === "auth_server") {
            now.openAuthServer(content.url);
            return;
          }
          if (content.kind === "pack_link") {
            now.go({ page: "library", subscribe: content.url });
            return;
          }
          const jars = content.paths.filter(isJar);
          const files = importableFiles(content.paths);
          if (jarTarget !== undefined && jars.length > 0) {
            const reason = jarTarget.lockReason();
            if (reason === undefined) jarTarget.onDrop(jars);
            else now.rejectLockedJars(reason);
            // 页面只收 .jar：一起拖进来的整合包、存档与资源包照常分流，不跟着 .jar 被丢下
            if (files.length > 0) now.openFiles(files, packTarget);
            return;
          }
          if (files.length > 0) {
            now.openFiles(files, packTarget);
            if (jars.length > 0) now.skipJars(jars.length);
          } else if (jars.length > 0 && now.placeJars !== undefined) now.placeJars(jars);
          else if (jars.length === 0) now.rejectUnsupported();
          else now.rejectJars();
          return;
        }
      }
    };
    port.onDrop(onEvent).then(
      (release) => {
        if (disposed) release();
        else unlisten = release;
      },
      (error: unknown) => routingRef.current.reportError(error),
    );
    return () => {
      disposed = true;
      if (unlisten !== null) unlisten();
    };
  }, [port]);

  return { registerFileDrop, registerJarDrop, registerPackDrop, hint };
}
