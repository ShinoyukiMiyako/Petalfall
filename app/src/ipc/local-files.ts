// 拖进窗口或导入整合包时选到的本地压缩包：按内容认出种类。只读，不占实例。

import { invoke } from "./bridge";

/** 压缩包按内容认出来的种类；unreadable 是不是 zip、已损坏或压缩方式不支持，unknown 是打得开却都不是。 */
export type LocalFileKindDto = "modpack" | "world" | "resource_pack" | "shader" | "data_pack" | "unknown" | "unreadable";

export interface LocalFileDto {
  kind: LocalFileKindDto;
  /** 资源包、光影或数据包在压缩包下一层的这个文件夹里：游戏只认根上的，要先解压。在根上或别的种类为 null。 */
  folder: string | null;
}

/** 认出 path（绝对路径）这个压缩包装的是什么。文件打不开时报错。 */
export const identifyLocalFile = (path: string): Promise<LocalFileDto> => invoke<LocalFileDto>("identify_local_file", { path });
