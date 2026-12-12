// 流程文案的汇总导出：页面与组件从这里引，不内联。文案按主题写在下面七个模块里，新文案加进所属的主题，不写在这个文件里。
// 文案表之间互相引用时直接引所在的模块，不经这里：经这里会把全部主题拉进来绕成环，模块顶层可能读到未初始化的值。
// 各主题共同的写法：产品名一律取自 app-info；插值一律经 domain/format 格式化；带插值的条目写成函数，参数缺失属于调用方的契约错误，直接抛出。

export * from "./accounts";
export * from "./common";
export * from "./crash";
export * from "./instance-state";
export * from "./notices";
export * from "./session";
export * from "./tasks";
