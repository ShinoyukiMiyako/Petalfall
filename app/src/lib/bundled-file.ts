// 随产物分发的文件（协议全文、附加条款、素材许可、须知、第三方许可清单）读不出来时的错误。
// message 是带称呼的整句：启动错误页与日志这类没有标题点名是哪份文件的地方，照原样就看得出是哪份没读到。
// 弹窗与引导程序协议页的读失败提示，标题已经写了「无法读取X」，正文只放 reason，同一句不说两遍。
// 抛出的地方只给是哪份文件、怎么失败的，句子在这里按界面语言取（lib/bundled-file-copy）。

import { bundledFileCopy } from "./bundled-file-copy";

export type BundledFile = "license" | "additionalTerms" | "assetLicense" | "thirdPartyLicenses" | "usageNotice" | "privacyNotice";

/** 读不出来的原因；url 是请求的地址，detail 是底下那个错误自己的说法。 */
export type BundledFailure =
  /** 请求本身失败，没有拿到响应。 */
  | { kind: "request"; url: string; detail: string }
  /** 状态码不对，例如文件不在。 */
  | { kind: "status"; url: string; status: number }
  /** 内容解析不了。 */
  | { kind: "parse"; url: string; detail: string }
  /** 须知的文首不合约定（lib/legal-notice）。 */
  | { kind: "notice-head" };

function failureReason(failure: BundledFailure): string {
  const copy = bundledFileCopy();
  switch (failure.kind) {
    case "request":
      return copy.requestFailed(failure.url, failure.detail);
    case "status":
      return copy.badStatus(failure.url, failure.status);
    case "parse":
      return copy.parseFailed(failure.url, failure.detail);
    case "notice-head":
      return copy.badNoticeHead;
  }
}

export class BundledFileError extends Error {
  /** 不带称呼的原因，如「/LICENSE.txt 返回 404」。 */
  readonly reason: string;

  /** options.cause 留着底下的原始错误（请求本身失败、内容解析不了）。 */
  constructor(file: BundledFile, failure: BundledFailure, options?: ErrorOptions) {
    const copy = bundledFileCopy();
    const reason = failureReason(failure);
    super(copy.message(copy.name[file], reason), options);
    this.name = "BundledFileError";
    this.reason = reason;
  }
}

/** 读失败提示里放在标题下的原文：随产物分发的文件只给原因（请求失败、状态码不对、内容解析不了都是）；别的错误照原文。 */
export function readFailureReason(error: Error): string {
  return error instanceof BundledFileError ? error.reason : error.message;
}
