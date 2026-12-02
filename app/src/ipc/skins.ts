// 换皮肤：把本机图片做成草稿、查能传什么、上传、恢复默认。图片字节只在后端，预览经材质协议的 /draft/ 取。
// 参数错误一律 invalid_argument，detail 为 { field, reason }：path 的 not_absolute、unreadable、too_large、
// unsupported_format、bad_size（另带 width、height）、decode_failed；draftKey 的 unknown_draft；
// model 的 slim_needs_modern；accountUuid 的 offline、expired。重新编码失败为 internal（reason encode_failed）。
// 账户与服务的失败用 AuthErrorCode：RateLimited、TextureRejected、TextureUploadNotAllowed、ReloginRequired、
// AppNotApproved、MsaClientIdMissing、ServiceUnavailable、Http、Yggdrasil 等。

import type { SkinInfoDto, SkinModel } from "./art";
import { invoke } from "./bridge";

export type SkinFormat = "modern" | "legacy";

export interface SkinDraftDto {
  /** /draft/<key>.png 的键，40 位小写十六进制；进程退出即失效。 */
  key: string;
  format: SkinFormat;
  suggested_model: SkinModel;
  hat: boolean;
}

export interface SkinUploadOptionsDto {
  skin: boolean;
  cape: boolean;
}

/**
 * 换之前那张皮肤：skin 可以「换回上一张」（键同样经 /draft/ 取图、交回 uploadSkin）；default 之前没有皮肤，
 * 换回就是恢复默认；unavailable 旧皮肤的缓存不在或不合规，只能恢复默认。
 */
export type PreviousSkinDto = { kind: "skin"; key: string; model: SkinModel } | { kind: "default" } | { kind: "unavailable" };

/** stale：服务器接受了，读回的档案还不是新皮肤。account_removed：换好了，但账户在等回音期间被删，没有写回。 */
export type SkinChangeNote = "stale" | "account_removed";

export interface SkinChangeDto {
  /** 换完之后这个账户画哪张，规则同 skin_info；账户已被删时为 null。 */
  skin: SkinInfoDto | null;
  previous: PreviousSkinDto;
  notes: SkinChangeNote[];
}

/** 校验并重新编码一张本机图片，登记成草稿。path 须是绝对路径。 */
export const prepareSkinFile = (path: string): Promise<SkinDraftDto> => invoke<SkinDraftDto>("prepare_skin_file", { path });

/** 这个账户能从落樱传哪几种材质。正版不联网；外置读一次会话档案。 */
export const skinUploadOptions = (accountUuid: string): Promise<SkinUploadOptionsDto> =>
  invoke<SkinUploadOptionsDto>("skin_upload_options", { accountUuid });

/** 把草稿（或 previous 给的上一张）上传为这个账户的皮肤。 */
export const uploadSkin = (accountUuid: string, draftKey: string, model: SkinModel): Promise<SkinChangeDto> =>
  invoke<SkinChangeDto>("upload_skin", { accountUuid, draftKey, model });

/** 恢复默认皮肤（外置登录为清除皮肤）。 */
export const resetSkin = (accountUuid: string): Promise<SkinChangeDto> => invoke<SkinChangeDto>("reset_skin", { accountUuid });
