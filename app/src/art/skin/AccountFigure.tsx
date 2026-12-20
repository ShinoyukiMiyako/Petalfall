import { useMemo } from "react";
import { cx } from "../../lib/util";
import { ArtCrossfade } from "../illustrations/ArtCrossfade";
import { BitmapCanvas } from "../illustrations/BitmapCanvas";
import { useDevicePixelRatio } from "../illustrations/canvas";
import { accountHue } from "../illustrations/seed";
import styles from "./AccountFigure.module.css";
import { FIGURE_FRAME, FIGURE_FRAME_PAD, FIGURE_SIZE, type FigureScale, type SkinSource } from "./layout";
import { mannequinSkin } from "./mannequin";
import { skinFigureCanvas } from "./render";
import { SpinningFigure } from "./SpinningFigure";
import { useSkin } from "./useSkin";

export interface AccountFigureProps {
  uuid: string;
  /** 同 AccountAvatar：null 没有可用皮肤，"loading" 还在读（保留正在显示的立绘，读到再换）。 */
  skin: SkinSource;
  /** 每个皮肤像素的 CSS px：4 / 5 / 6，布局方框对应 64 × 128、80 × 160、96 × 192。 */
  scale: FigureScale;
  /** 单独出现时的可访问名称；不传则 aria-hidden。 */
  label?: string;
  /** 可以拖动转身，真皮肤与人偶都是。 */
  interactive?: boolean;
  className?: string;
}

/**
 * 角色立绘：皮肤盒子的 3D 正交投影，含外层。只用于主页问候卡、账户页聚光卡与账户卡、离线账户弹窗、更换皮肤弹窗。
 * 皮肤信息带披风时背后画上披风（只认 64 × 32，取不到或尺寸不对就不画），披风与皮肤一起换上；人偶不画披风。
 * 取不到皮肤时画人偶，手臂宽按皮肤体型，没有皮肤信息（含还在读）时按宽体型。换了皮肤或披风、或换了账户而皮肤信息还在读时，
 * 旧立绘留到新皮肤取到，两张交叉淡化。
 *
 * 根元素仍按 16 × 32 占位：底边是脚底基线，各处的脚下投影和页面布局都以它为准。
 * 投影比这个方框宽也比它高，画在四周外扩的外框里，外框不参与布局。
 */
export function AccountFigure({ uuid, skin, scale, label, interactive = false, className }: AccountFigureProps) {
  const dpr = useDevicePixelRatio();
  const shown = useSkin(skin, true);
  const frameWidth = FIGURE_FRAME.width * scale;
  const frameHeight = FIGURE_FRAME.height * scale;
  const pad = FIGURE_FRAME_PAD * scale;
  const canvas = (bitmap: CanvasImageSource) => <BitmapCanvas bitmap={bitmap} cssWidth={frameWidth} cssHeight={frameHeight} dpr={dpr} />;
  const model = skin === null || skin === "loading" ? "wide" : skin.model;
  // 引用要稳定：SpinningFigure 把皮肤变化当作重置姿态的信号
  const mannequin = useMemo(() => mannequinSkin(accountHue(uuid), model), [uuid, model]);
  const real = shown === null ? null : interactive ? <SpinningFigure skin={shown.skin} scale={scale} dpr={dpr} /> : canvas(skinFigureCanvas(shown.skin, scale, dpr));
  // 真皮肤盖在上面时人偶已经淡出，不再接拖动，只贴默认姿态的成图；两种画法在默认姿态下逐像素相同，换的时候不跳
  const fallback = interactive && shown === null ? <SpinningFigure skin={mannequin} scale={scale} dpr={dpr} /> : canvas(skinFigureCanvas(mannequin, scale, dpr));
  return (
    <span
      className={cx(styles.figure, className)}
      style={{ width: FIGURE_SIZE.width * scale, height: FIGURE_SIZE.height * scale }}
      data-sk-art="skin"
      data-art={shown ? "skin" : "mannequin"}
      role={label === undefined ? undefined : "img"}
      aria-label={label}
      aria-hidden={label === undefined ? true : undefined}
    >
      <span className={styles.frame} style={{ left: -pad, top: -pad, width: frameWidth, height: frameHeight }}>
        <ArtCrossfade fallback={fallback} real={real} realKey={shown === null ? undefined : shown.key} />
      </span>
    </span>
  );
}
