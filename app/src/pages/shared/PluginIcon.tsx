// 插件图标：安装时由后端重编码过的规范 PNG，经 IPC 取字节、解码成位图后画进 canvas（不走图片地址，内容安全策略不变）。
// 插件没有图标、取图或解码失败时画通用的 layers 图标；失败记一条 warn，不显示裂图。

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Icon, type IconSize } from "../../art/Icon";
import { prepareDisplayCanvas, useDevicePixelRatio } from "../../art/illustrations/canvas";
import { loadIcon } from "../../state/plugins";

export interface PluginIconProps {
  id: string;
  /** 换了版本就是另一张图标：按 id 与版本重取。 */
  version: string;
  hasIcon: boolean;
  size: IconSize;
}

/** 纯装饰，aria-hidden：名称由旁边的文字给出。 */
export function PluginIcon({ id, version, hasIcon, size }: PluginIconProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const dpr = useDevicePixelRatio();
  const key = `${id}@${version}`;
  const [loaded, setLoaded] = useState<{ key: string; bitmap: ImageBitmap } | null>(null);

  useEffect(() => {
    if (!hasIcon) return;
    let alive = true;
    loadIcon(id).then(
      (bitmap) => {
        if (!alive) {
          bitmap.close();
          return;
        }
        setLoaded({ key, bitmap });
      },
      (error: unknown) => {
        console.warn(`[plugin] 插件 ${id} 的图标读取失败，改用通用图标`, error);
      },
    );
    return () => {
      alive = false;
    };
  }, [id, key, hasIcon]);

  // 位图跟着状态走：被新位图顶替或卸载时才关
  const bitmap = loaded === null ? null : loaded.bitmap;
  useEffect(() => {
    if (bitmap === null) return;
    return () => bitmap.close();
  }, [bitmap]);

  const shown = hasIcon && loaded !== null && loaded.key === key ? loaded.bitmap : null;
  useLayoutEffect(() => {
    if (shown === null) return;
    const canvas = canvasRef.current;
    if (canvas === null) throw new Error("插件图标的 <canvas> 尚未挂载");
    prepareDisplayCanvas(canvas, size, size, dpr, true).drawImage(shown, 0, 0, shown.width, shown.height, 0, 0, canvas.width, canvas.height);
  }, [shown, size, dpr]);

  if (shown === null) return <Icon name="layers" size={size} />;
  return <canvas ref={canvasRef} style={{ width: size, height: size }} aria-hidden="true" />;
}
