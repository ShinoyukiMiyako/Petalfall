# 中文名对照表

`mcmod-names.tsv` 由 `.github/scripts/mod-names.mjs` 根据 [MC 百科](https://www.mcmod.cn)的条目页生成。落樱在编译时将对照表嵌入启动器，运行时在本地查询中文名，不向 MC 百科发送请求。

当前对照表收录了首批采集的 3,241 条模组记录，整合包记录为 0 条。其余条目待全量导出或采集后补充。

## 来源与许可

对照表的数据整理自 [MC 百科（mcmod.cn）](https://www.mcmod.cn)，按 [CC BY-NC-SA 3.0 CN](https://creativecommons.org/licenses/by-nc-sa/3.0/cn/) 许可分发。商业分发落樱时，必须在编译前移除或替换这份对照表。

## 重新生成

将采集的模组条目保存为 `raw-m.jsonl`，在仓库根目录运行以下命令。已有整合包数据时，可在 `raw-m.jsonl` 后加上 `raw-p.jsonl`。

```sh
node .github/scripts/mod-names.mjs build --raw raw-m.jsonl --out crates/petalfall-modplatform/data/mcmod-names.tsv
node .github/scripts/mod-names.mjs check --tsv crates/petalfall-modplatform/data/mcmod-names.tsv
```

如需更正名称，请在 MC 百科的对应条目页提交修订。请勿手动修改 TSV 文件，重新生成时会覆盖手动修改的内容。
