// 披风：正版切换与隐藏，外置上传与清除。命令只回答结果，图片走材质协议的 /cape/ 与 /draft/。
// 参数错误一律 invalid_argument，detail 为 { field, reason }：accountUuid 的 offline、expired、unsupported_account
// （正版账户调外置命令或反过来），三者都另带 uuid；draftKey 的 unknown_draft、bad_size（草稿不是 64 × 32，另带 width、height）；
// path 的错误同 prepareSkinFile。账户不存在报 AccountNotFound；账户与服务的失败用 AuthErrorCode，同换皮肤。

import type { CapeInfoDto } from "./art";
import { invoke } from "./bridge";
import type { SkinChangeNote } from "./skins";

/** 正版账户拥有的一件披风。preview 为 null：预览图没下下来，只显示名字。 */
export interface OwnedCapeDto {
  /** 切换时原样交回 setCape。 */
  id: string;
  /** 披风名；档案没给时为 null。 */
  alias: string | null;
  /** 当前启用的那一件。 */
  active: boolean;
  preview: CapeInfoDto | null;
}

export interface CapeDraftDto {
  /** /draft/<key>.png 的键，40 位小写十六进制；与皮肤草稿同一张表，进程退出即失效。 */
  key: string;
}

/** 换披风的结果；成功后前端让 skin:<uuid> 失效，立绘按新的皮肤信息重画。notes 的取值同换皮肤。 */
export interface CapeChangeDto {
  notes: SkinChangeNote[];
}

/** 正版账户拥有的全部披风。读一次档案，不写回账户；令牌过期时先续期。 */
export const listOwnedCapes = (accountUuid: string): Promise<OwnedCapeDto[]> => invoke<OwnedCapeDto[]>("list_owned_capes", { accountUuid });

/** 正版：显示拥有的一件披风，capeId 为 null 即不显示披风。 */
export const setCape = (accountUuid: string, capeId: string | null): Promise<CapeChangeDto> => invoke<CapeChangeDto>("set_cape", { accountUuid, capeId });

/** 校验并重新编码一张本机披风图，登记成草稿。path 须是绝对路径，图片只收 64 × 32 的 PNG。 */
export const prepareCapeFile = (path: string): Promise<CapeDraftDto> => invoke<CapeDraftDto>("prepare_cape_file", { path });

/** 外置：把草稿上传为这个账户的披风。服务器不允许上传披风时报 TextureUploadNotAllowed，不发任何写请求。 */
export const uploadCape = (accountUuid: string, draftKey: string): Promise<CapeChangeDto> => invoke<CapeChangeDto>("upload_cape", { accountUuid, draftKey });

/** 外置：清除披风。 */
export const resetCape = (accountUuid: string): Promise<CapeChangeDto> => invoke<CapeChangeDto>("reset_cape", { accountUuid });
