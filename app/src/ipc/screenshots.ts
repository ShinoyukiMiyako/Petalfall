// 实例截图：列出、在资源管理器里定位、复制到剪贴板、设为卡面背景、移至回收站。
//
// 截图在实例运行时的工作目录下的 screenshots 里，不隔离的实例共用游戏目录里的那一份。前端只传实例 id 与截图文件名，
// 路径由后端解析；原图与缩略图经材质协议按列表给的 key 取（mc/art 的 shotUrl、shotThumbUrl）。
// 文件名不是单段图片文件名报 invalid_argument（detail.field 为 file_name，reason 为 unsafe）；列表之后截图已被删除或改名时，
// 定位、复制与设为卡面背景报 invalid_argument（reason 为 screenshot_missing），移至回收站跳过它。

import { invoke } from "./bridge";
import type { InstanceSettingsDto } from "./instances";

export interface ScreenshotDto {
  file_name: string;
  size_bytes: number;
  /** 截图时刻：文件的修改时刻（Unix 毫秒）。 */
  taken_at: number;
  /** 材质协议 /shot/ 与 /shot-thumb/ 路径用的键。 */
  key: string;
  /** 宽与高；文件头读不懂（坏文件，或游戏还没写完）时都为 null。 */
  width: number | null;
  height: number | null;
}

/** 实例的截图，新的在前；还没截过图时为空。 */
export const listScreenshots = (id: string): Promise<ScreenshotDto[]> => invoke<ScreenshotDto[]>("list_screenshots", { id });

/** 在资源管理器里定位并选中这张截图；系统打不开报 open_failed。 */
export const revealScreenshot = (id: string, fileName: string): Promise<void> => invoke<void>("reveal_screenshot", { id, fileName });

/**
 * 把这张截图复制到系统剪贴板，换掉原有的内容。图片读不了或解码失败报 invalid_argument（detail.reason 同卡面图片的导入），
 * 剪贴板被其他程序占着、写不进去报 clipboard_failed。
 */
export const copyScreenshot = (id: string, fileName: string): Promise<void> => invoke<void>("copy_screenshot", { id, fileName });

/** 把这张截图导入成实例的卡面背景，同时把背景设为图片，返回写下的设置。其余规则同 import_cover_image 的背景位。 */
export const setScreenshotAsCover = (id: string, fileName: string): Promise<InstanceSettingsDto> =>
  invoke<InstanceSettingsDto>("set_screenshot_as_cover", { id, fileName });

/** 把这些截图移至回收站，返回实际移走的张数（已经不在的跳过）。改名、删除、移动实例进行中报 instance_busy。 */
export const trashScreenshots = (id: string, fileNames: readonly string[]): Promise<number> =>
  invoke<number>("trash_screenshots", { id, fileNames: [...fileNames] });
