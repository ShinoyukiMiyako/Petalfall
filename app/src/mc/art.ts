// 原版材质与远程图片的取址入口。图片字节由后端的 petalfall-tex 自定义协议提供：
//   /art/<路径>.png?v=<材质源版本>   方块材质与默认皮肤（规则见 whitelist）
//   /panorama/0.png                  樱花林全景正面
//   /skin/<sha1(皮肤 URL)>.png       已下载的远程皮肤
//   /cape/<sha1(披风 URL)>.png       已下载的远程披风
//   /draft/<sha1(PNG 字节)>.png      换皮肤、换披风时还没上传的草稿与换下的上一张皮肤（只在后端内存）
//   /thumb/<sha1(远程图 URL)>        已登记并缓存的远程缩略图
//   /cover/<sha1(本机路径)>          实例卡面的玩家图片（列实例时由后端登记）
//   /shot/<键>、/shot-thumb/<键>      实例截图的原图与缩略图（列截图时由后端登记）
//   /pack/<键>                       资源包与光影包自带的 pack.png（列资源包、光影包时由后端登记）
// 材质只从玩家本机的游戏文件读取：材质源为 null（还没装任何游戏）时 artUrl 返回 null，调用方直接画回落图形，
// 一个请求都不发。材质源版本写进 v 参数，协议响应是 immutable 缓存，换版本时旧缓存自然失效。

import { useSyncExternalStore } from "react";
import { sha1Hex } from "./sha1";
import { isArtPath } from "./whitelist";

export const TEX_SCHEME = "petalfall-tex";

/**
 * 自定义协议在页面里的源。Windows 与 Android 的 WebView 不认自定义 scheme，Tauri 改写成
 * http://<scheme>.localhost；其余平台是 <scheme>://localhost。本工程未开启 https 方案。
 */
export function texOrigin(userAgent: string = navigator.userAgent): string {
  return /Windows|Android/.test(userAgent) ? `http://${TEX_SCHEME}.localhost` : `${TEX_SCHEME}://localhost`;
}

// ---------------------------------------------------------------- 材质可用状态

export interface ArtStatus {
  /**
   * 当前材质源（本机选中的原版客户端版本）；null 表示本机没有可用的客户端。degraded：本机只有 1.20 之前的版本，
   * 推荐里较新的方块缺材质、画成徽记，下载来的最新正式版会盖过它。legacySkins：材质源早于 1.19.3，默认皮肤只有
   * 史蒂夫与艾利克斯两款，离线账户按旧版规则选（降级源里 1.19.3、1.19.4 已是 18 款，不能由 degraded 推出）。
   */
  source: { versionId: string; degraded: boolean; legacySkins: boolean } | null;
  /** 樱花林全景对象在本机存在且哈希正确。 */
  panorama: boolean;
}

/** 后端 art_status 的返回形状（serde 默认 snake_case）。 */
export interface ArtStatusDto {
  source: { version_id: string; degraded: boolean; legacy_skins: boolean } | null;
  panorama: boolean;
}

export const NO_ART: ArtStatus = { source: null, panorama: false };

export function artStatusFromDto(dto: ArtStatusDto): ArtStatus {
  if (typeof dto !== "object" || dto === null) throw new Error(`art_status 返回值不是对象：${JSON.stringify(dto)}`);
  if (typeof dto.panorama !== "boolean") throw new Error(`art_status.panorama 不是布尔值：${JSON.stringify(dto)}`);
  if (dto.source === null) return { source: null, panorama: dto.panorama };
  if (typeof dto.source !== "object" || typeof dto.source.version_id !== "string" || dto.source.version_id === "" || typeof dto.source.degraded !== "boolean" || typeof dto.source.legacy_skins !== "boolean") {
    throw new Error(`art_status.source 形状不对：${JSON.stringify(dto)}`);
  }
  return { source: { versionId: dto.source.version_id, degraded: dto.source.degraded, legacySkins: dto.source.legacy_skins }, panorama: dto.panorama };
}

let status: ArtStatus = NO_ART;
const statusListeners = new Set<() => void>();
const invalidators = new Set<() => void>();

export function getArtStatus(): ArtStatus {
  return status;
}

/**
 * 换成新的材质状态。材质源或全景可用性有变化时先让取图缓存失效（失败结果也缓存着，
 * 首次装好游戏后要重新取），再通知订阅者重绘，全程不需要重启。
 */
export function setArtStatus(next: ArtStatus): void {
  const same = next.panorama === status.panorama && next.source?.versionId === status.source?.versionId && next.source?.degraded === status.source?.degraded && next.source?.legacySkins === status.source?.legacySkins;
  if (same) return;
  status = next;
  for (const invalidate of [...invalidators]) invalidate();
  for (const listener of [...statusListeners]) listener();
}

export function subscribeArtStatus(listener: () => void): () => void {
  statusListeners.add(listener);
  return () => statusListeners.delete(listener);
}

/** 材质状态变化时要失效的缓存在这里登记。 */
export function onArtInvalidated(invalidate: () => void): () => void {
  invalidators.add(invalidate);
  return () => invalidators.delete(invalidate);
}

export function useArtStatus(): ArtStatus {
  return useSyncExternalStore(subscribeArtStatus, getArtStatus, getArtStatus);
}

// ---------------------------------------------------------------- 地址

/**
 * 原版材质的唯一取址函数。路径不合取址规则是编程错误，直接抛；本机没有材质源时返回 null。
 * 合规的方块材质在当前材质源里不一定存在（目录来自旧材质源、手改设置），取不到由取图层回落。
 */
export function artUrl(path: string): string | null {
  if (!isArtPath(path)) throw new Error(`原版材质路径不在白名单：${path}`);
  if (status.source === null) return null;
  return `${texOrigin()}/art/${path}.png?v=${encodeURIComponent(status.source.versionId)}`;
}

/** 樱花林全景；本机没有该对象时返回 null。 */
export function panoramaUrl(): string | null {
  return status.panorama ? `${texOrigin()}/panorama/0.png` : null;
}

/** 这个地址的图是不是从材质源读的。皮肤、披风与草稿的地址按来源或内容的哈希取名，换了材质源图也不变。 */
export function fromArtSource(url: string): boolean {
  return url.startsWith(`${texOrigin()}/art/`) || url.startsWith(`${texOrigin()}/panorama/`);
}

const SHA1_HEX = /^[0-9a-f]{40}$/;

/** 远程皮肤：sha1 由后端的皮肤信息给出（下载缓存的文件名）。 */
export function skinUrl(sha1: string): string {
  if (!SHA1_HEX.test(sha1)) throw new Error(`皮肤缓存键不是 40 位小写十六进制：${sha1}`);
  return `${texOrigin()}/skin/${sha1}.png`;
}

/** 远程披风：sha1 由后端的皮肤信息或披风列表给出（下载缓存的文件名）。 */
export function capeUrl(sha1: string): string {
  if (!SHA1_HEX.test(sha1)) throw new Error(`披风缓存键不是 40 位小写十六进制：${sha1}`);
  return `${texOrigin()}/cape/${sha1}.png`;
}

/** 换皮肤的草稿或换下的上一张：键由 prepare_skin_file 与换皮肤的结果给出。 */
export function draftSkinUrl(key: string): string {
  if (!SHA1_HEX.test(key)) throw new Error(`皮肤草稿键不是 40 位小写十六进制：${key}`);
  return `${texOrigin()}/draft/${key}.png`;
}

/** 实例卡面的玩家图片：键由实例列表给出（后端登记时算好）。 */
export function coverImageUrl(key: string): string {
  if (!SHA1_HEX.test(key)) throw new Error(`卡面图片的取图键不是 40 位小写十六进制：${key}`);
  return `${texOrigin()}/cover/${key}`;
}

/** 实例截图的原图：键由截图列表给出（后端登记时算好）。 */
export function shotUrl(key: string): string {
  if (!SHA1_HEX.test(key)) throw new Error(`截图的取图键不是 40 位小写十六进制：${key}`);
  return `${texOrigin()}/shot/${key}`;
}

/** 实例截图的缩略图：长边不超过 480 的 JPEG，由后端第一次取时生成并缓存。 */
export function shotThumbUrl(key: string): string {
  if (!SHA1_HEX.test(key)) throw new Error(`截图的取图键不是 40 位小写十六进制：${key}`);
  return `${texOrigin()}/shot-thumb/${key}`;
}

/** 资源包、光影包自带的图标（pack.png）：键由 list_packs 给出（后端登记时算好）。 */
export function packIconUrl(key: string): string {
  if (!SHA1_HEX.test(key)) throw new Error(`资源包图标的取图键不是 40 位小写十六进制：${key}`);
  return `${texOrigin()}/pack/${key}`;
}

/** 远程缩略图在协议里的地址。只接受 http(s) 地址；地址要先经后端登记、下载进缓存才取得到。 */
export function thumbUrl(remoteUrl: string): string {
  const protocol = new URL(remoteUrl).protocol;
  if (protocol !== "https:" && protocol !== "http:") throw new Error(`远程缩略图只接受 http(s) 地址：${remoteUrl}`);
  return `${texOrigin()}/thumb/${sha1Hex(remoteUrl)}`;
}

// ---------------------------------------------------------------- 远程缩略图

/** 一次登记。settled：后端已经答复，target 可以取图了。 */
interface ThumbRegistration {
  target: Promise<string>;
  settled: boolean;
}

/** 各解析函数登记过的地址。 */
const thumbRegistries = new Set<Map<string, ThumbRegistration>>();

/** 后端的图片缓存清空之后调用：登记过的图已经删掉，下次取同一地址时重新登记、下载。 */
export function forgetThumbs(): void {
  for (const registered of thumbRegistries) registered.clear();
}

/**
 * 把资源平台、资讯接口给出的图片地址换成可以直接取图的地址：
 * - http(s)：先经后端登记（下载并写入磁盘缓存），再走协议的 /thumb/ 路径；同一地址只登记一次，直到 forgetThumbs，
 *   或调用方带 renew 再要：后端的缓存超过总量上限会删掉久没用的图，登记过的地址这时取图答 404。
 * - data:image/...：服务器列表协议返回的内嵌图标，不走缓存，原样使用。
 * - 协议自身的地址（例如后端给出的 jar 内 Mod 图标）：原样使用。
 * register 由外壳注入后端的登记命令；登记失败时抛出，并允许下次重试。
 */
export function createThumbResolver(register: (remoteUrl: string) => Promise<unknown>): (url: string, renew?: boolean) => Promise<string> {
  const registered = new Map<string, ThumbRegistration>();
  thumbRegistries.add(registered);
  // async：非法地址在 thumbUrl 里同步抛出，也统一表现为被拒绝的 Promise
  return async (url, renew = false) => {
    if (url.startsWith("data:image/")) return url;
    if (url.startsWith(`${texOrigin()}/`)) return url;
    const known = registered.get(url);
    // 404 的只会是已经答复过的那次登记；还没答复的是同一张图的另一处刚重新登记的，等它就行，不重复下载
    if (known && !(renew && known.settled)) return known.target;
    const target = thumbUrl(url);
    const registration: ThumbRegistration = {
      settled: false,
      target: register(url).then(
        () => {
          registration.settled = true;
          return target;
        },
        (error: unknown) => {
          registered.delete(url);
          throw error;
        },
      ),
    };
    registered.set(url, registration);
    return registration.target;
  };
}
