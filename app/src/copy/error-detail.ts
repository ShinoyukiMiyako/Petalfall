// 后端错误码的译表写句子用的小工具：detail 带着要写的参数就用写明参数的那一句，没带就退到笼统的一句。
// 同一个错误码可能从几处报出来，带的细节不全一样；任务日志与实例的未完成标记只存错误码与原文，一项细节都没有。

import type { LaunchCauseDto } from "../ipc/backend-reasons";

/** 后端错误带的结构化细节；没带时为空对象。 */
export type ErrorDetail = Readonly<Record<string, unknown>>;

/** 一条译文：固定的一句，或按 detail 写出的一句。 */
export type ErrorText = string | ((detail: ErrorDetail) => string);

/** 启动失败的原因的译文，一个种类一条：没有参数的是整句，有参数的是函数。 */
export type LaunchCauseText = { readonly [K in LaunchCauseDto["kind"]]: string | ((cause: Extract<LaunchCauseDto, { kind: K }>) => string) };

interface FieldValues {
  text: string;
  number: number;
  /** 字符串数组，例如依赖它的实例名。 */
  names: readonly string[];
  /** distribution_blocked 的 files：取出各项的文件名。 */
  files: readonly string[];
}

function textOf(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

/** 空数组与混进别的类型的数组都当作没带：没有名字可写。 */
function namesOf(values: unknown, name: (value: unknown) => string | null): readonly string[] | null {
  if (!Array.isArray(values) || values.length === 0) return null;
  const names = values.map(name);
  return names.every((n) => n !== null) ? names : null;
}

const READ: { readonly [K in keyof FieldValues]: (value: unknown) => FieldValues[K] | null } = {
  text: textOf,
  number: (value) => (typeof value === "number" ? value : null),
  names: (value) => namesOf(value, textOf),
  files: (value) => namesOf(value, (file) => (typeof file === "object" && file !== null ? textOf((file as Record<string, unknown>).file_name) : null)),
};

/** 按 detail 写出一条译文。 */
export function errorSentence(text: ErrorText, detail: ErrorDetail): string {
  return typeof text === "string" ? text : text(detail);
}

/** detail 带齐了 fields 里的每一项就用 full，缺任何一项用 otherwise。 */
export function withDetail<F extends Readonly<Record<string, keyof FieldValues>>>(fields: F, full: (values: { readonly [K in keyof F]: FieldValues[F[K]] }) => string, otherwise: ErrorText): ErrorText {
  return (detail) => {
    const values: Record<string, unknown> = {};
    for (const [key, kind] of Object.entries(fields)) {
      const value = READ[kind](detail[key]);
      if (value === null) return errorSentence(otherwise, detail);
      values[key] = value;
    }
    return full(values as { readonly [K in keyof F]: FieldValues[F[K]] });
  };
}

/** 按 detail 里 field 这一项的取值（原因码、种类）挑句子；没带或没有对应的句子时用 otherwise。 */
export function byKind(field: string, cases: Readonly<Record<string, ErrorText>>, otherwise: ErrorText): ErrorText {
  return (detail) => {
    const kind = String(detail[field]);
    return errorSentence(Object.hasOwn(cases, kind) ? cases[kind] : otherwise, detail);
  };
}

/** 参数放在 detail 的 field 这个对象里（移动、复制与升级的拦截项）：照它里面的各项写。 */
export function within(field: string, text: ErrorText): ErrorText {
  return (detail) => {
    const inner = detail[field];
    return errorSentence(text, typeof inner === "object" && inner !== null ? (inner as ErrorDetail) : {});
  };
}
