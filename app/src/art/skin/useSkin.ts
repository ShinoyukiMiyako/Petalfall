import { useMemo, useState } from "react";
import { artUrl, capeUrl, draftSkinUrl, skinUrl, useArtStatus } from "../../mc/art";
import { peekArt, preloadArt, useArt, type ArtState } from "../../mc/useArt";
import { capeFormat, skinFormat, type SkinRef, type SkinSource } from "./layout";
import type { LoadedSkin } from "./render";

const warnedSizes = new Set<string>();

function warnOnce(url: string, message: string): void {
  if (warnedSizes.has(url)) return;
  warnedSizes.add(url);
  console.warn(message);
}

/** 皮肤位图的地址：远程皮肤按缓存键，草稿按草稿键，默认皮肤按白名单路径；本机没有材质源时默认皮肤为 null。 */
function skinAddress(skin: SkinRef): string | null {
  switch (skin.kind) {
    case "remote":
      return skinUrl(skin.sha1);
    case "draft":
      return draftSkinUrl(skin.key);
    case "default":
      return artUrl(skin.path);
  }
}

/** 这个地址的位图还没落定：取图缓存里既没有成功也没有失败。 */
function pending(url: string | null, art: ArtState): boolean {
  return url !== null && art.kind === "missing" && peekArt(url) === undefined;
}

/**
 * 把一批皮肤位图先取进缓存，之后挂上的头像、立绘第一帧就是皮肤，不先闪人偶再交叉（离线账户弹窗预取 18 套默认皮肤）。
 * 地址规则与 useSkin 相同，本机没有材质源时默认皮肤不发请求：材质源会变，调用方订阅 useArtStatus()、变了再调一次。
 */
export function preloadSkins(skins: readonly SkinRef[]): void {
  const urls: string[] = [];
  for (const skin of skins) {
    const url = skinAddress(skin);
    if (url !== null) urls.push(url);
  }
  preloadArt(urls);
}

/**
 * 正在显示的皮肤：位图，加上它的来源（远程皮肤的 sha1、草稿键、默认皮肤的路径，带披风时再接上披风的 sha1）。
 * 来源变了就是另一张图，交叉淡化以它为 key。
 */
export interface ShownSkin {
  skin: LoadedSkin;
  key: string;
}

/**
 * 取皮肤位图：远程皮肤按缓存键走协议的 /skin/，默认皮肤按白名单路径走 /art/（本机没有材质源时不发请求）。
 * 取不到或尺寸不是 64 × 64 / 64 × 32 时返回 null，调用方显示人偶。
 * 还没有结果可换的这段时间先给上一张已就绪的，到了再换：换地址（刷新账户后换了皮肤、材质源变了）时新图还在取，
 * 或皮肤信息还在读（"loading"，换了账户）。不中途落回人偶，旧图与新图之间是一次交叉淡化，而不是皮肤、人偶、皮肤闪两下。
 * 新图取不到、或读到的是「没有皮肤」才回落人偶；读取中又没有上一张可给时先是人偶。
 *
 * withCape 为真（立绘）且皮肤信息带披风时，同时按 sha1 走 /cape/ 取披风图；头像传假，不发 /cape/ 请求。
 * 披风图还没落定同样算没有结果可换，等它和皮肤一起换上，只交叉一次；披风取不到或不是 64 × 32 就不画披风，皮肤照常显示。
 */
export function useSkin(skin: SkinSource, withCape = false): ShownSkin | null {
  // 订阅材质状态：默认皮肤的地址随材质源变化
  useArtStatus();
  const ref = skin === "loading" ? null : skin;
  const url = ref === null ? null : skinAddress(ref);
  const art = useArt(url);
  // 不要披风、没有披风，或皮肤本身没有地址（本机没有材质源，只能画人偶）时传 null：钩子照常调用，不发请求
  const capeSha1 = withCape && url !== null && ref !== null && ref.cape !== undefined ? ref.cape.sha1 : null;
  const capeAddress = capeSha1 === null ? null : capeUrl(capeSha1);
  const capeArt = useArt(capeAddress);
  const bitmap = ref !== null && art.kind === "ready" ? art.bitmap : null;
  const format = bitmap === null ? null : skinFormat(bitmap.width, bitmap.height);
  if (bitmap !== null && format === null && url !== null) {
    warnOnce(url, `[art] 皮肤尺寸 ${bitmap.width}x${bitmap.height} 不是 64x64 或 64x32，显示人偶：${url}`);
  }
  const capeBitmap = capeArt.kind === "ready" ? capeArt.bitmap : null;
  if (capeBitmap !== null && capeAddress !== null && !capeFormat(capeBitmap.width, capeBitmap.height)) {
    warnOnce(capeAddress, `[art] 披风尺寸 ${capeBitmap.width}x${capeBitmap.height} 不是 64x32，不画披风：${capeAddress}`);
  }
  // 披风图取不到或尺寸不认时为 null：皮肤照画，不画披风
  const capeShown = capeBitmap !== null && capeFormat(capeBitmap.width, capeBitmap.height) ? capeBitmap : null;
  const capePending = pending(capeAddress, capeArt);
  const model = ref === null ? null : ref.model;
  // 默认皮肤的帽子层都是正常的透明外层，直接叠；远程皮肤与草稿由后端按像素判定
  const hat = ref === null || ref.kind === "default" ? true : ref.hat;
  const key = ref === null ? null : ref.kind === "default" ? ref.path : ref.kind === "remote" ? ref.sha1 : ref.key;
  const usable = bitmap !== null && format !== null;
  // 引用要稳定：SpinningFigure 把皮肤变化当作重置姿态的信号，每次渲染给新对象的话，问候卡随下载进度一刷新，拖动就断了
  const fresh = useMemo(() => {
    if (bitmap === null || format === null || model === null || key === null || capePending) return null;
    const cape = capeShown === null || capeSha1 === null ? null : { bitmap: capeShown, key: capeSha1 };
    return { skin: { bitmap, format, hat, model, cape }, key: cape === null ? key : `${key}+cape:${cape.key}` };
  }, [bitmap, format, hat, model, key, capePending, capeShown, capeSha1]);
  // 还没有结果可换：皮肤信息还在读，或皮肤的位图还没落定，或皮肤已能画而披风图还没落定。皮肤画不了时不必再等披风
  const waiting = skin === "loading" || pending(url, art) || (usable && capePending);
  const [held, setHeld] = useState<ShownSkin | null>(fresh);
  if (fresh !== null && fresh !== held) setHeld(fresh);
  if (fresh === null && !waiting && held !== null) setHeld(null);
  if (fresh !== null) return fresh;
  return waiting ? held : null;
}
