// 主页私有的数值尺寸。Cover 的高度、花枝插画与 Skeleton 的轮廓只接受数值；它们必须与真实内容同尺寸（加载完不跳动），
// 所以集中写在这里，取值依据写在每一项旁边。其余布局尺寸写在 home.module.css 的具名变量里。

import { CAPSULE_HEIGHT } from "../../launch/LaunchCapsule";

/** 问候卡右上角半透明樱花枝的画框尺寸：窄档收小一档，免得伸到长用户名底下。 */
export const GREET_BRANCH_SIZE = {
  compact: { width: 144, height: 94 },
  wide: { width: 180, height: 116 },
} as const;

/** 资讯详情弹窗的头图高度。 */
export const NEWS_HERO_HEIGHT = 176;

export const SKELETON_SIZE = {
  /** 问候卡名字：title 字阶行高。 */
  greetName: 30,
  /** sm 标签高。 */
  tagSm: 18,
  /** 大卡左上角「继续游玩」标签的宽：sm 标签左右各 6、12 号图标、间距 4、四个 12 号字。 */
  continueTag: 76,
  /** sm 按钮高，也是大卡顶行的定高。 */
  buttonSm: 30,
  /** 大卡右上角卡包序号标签（sm 标签：左右各 6、12 号图标、间距 4、「10/12」五个 12 号等宽数字）骨架与慢提示预留的宽。 */
  deckBadge: 56,
  /** 继续游玩大卡的实例名：hero 字阶行高。 */
  heroName: 34,
  /** 同上，wide 档改用 display 字阶的行高。 */
  heroNameWide: 38,
  /** lg 启动胶囊高。 */
  capsule: CAPSULE_HEIGHT.lg,
  /** 资讯与服务器行的缩略图。 */
  rowThumb: 40,
} as const;
