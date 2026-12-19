# 中文名对照表

`mcmod-names.tsv` 由 `.github/scripts/mod-names.mjs` 根据 [MC 百科](https://www.mcmod.cn)的条目页生成。公开仓库不存放 `mcmod-names.tsv` 本体（已列入 `.gitignore`），只存放其 SHA-256 摘要文件 `mcmod-names.sha256`：

- **官方构建**（设了 `PETALFALL_OFFICIAL_BUILD`）：编译前由 `.github/scripts/fetch-mod-names.mjs` 凭只读凭据从私有存储桶拉取 `mcmod-names/<sha256>.tsv`，核对 SHA-256 与 TSV 格式后写入本目录，`build.rs` 将其拷入 `OUT_DIR` 内嵌进启动器；缺失或为空表时编译直接失败。
- **自行构建**（外部贡献者或干净克隆）：本目录没有 `mcmod-names.tsv` 时，`build.rs` 自动生成只含注释的空表，编译与全部测试均正常通过，启动器运行时跳过中文查询改写与中文名挂名。

启动器运行时只读编译期内嵌的数据，不向 MC 百科或私有存储桶发送任何请求。

## 来源与许可

官方发行版内嵌的对照表数据整理自 [MC 百科（mcmod.cn）](https://www.mcmod.cn)，按 [CC BY-NC-SA 3.0 CN](https://creativecommons.org/licenses/by-nc-sa/3.0/cn/) 许可署名并以相同方式共享。商业分发落樱时，不得注入或分发这份对照表。

## 重新生成与上传（维护者）

1. 将采集的模组条目保存为 `raw-m.jsonl`，在仓库根目录运行以下命令（已有整合包数据时在后面加上 `raw-p.jsonl`）：

```sh
node .github/scripts/mod-names.mjs build --raw raw-m.jsonl --out crates/petalfall-modplatform/data/mcmod-names.tsv
node .github/scripts/mod-names.mjs check --tsv crates/petalfall-modplatform/data/mcmod-names.tsv
```

2. 计算新表的 SHA-256（LF 字节），以 `mcmod-names/<sha256>.tsv` 为对象键上传至私有存储桶 `petalfall-private`，再把 64 位小写十六进制摘要写入 `crates/petalfall-modplatform/data/mcmod-names.sha256` 提交。

如需更正名称，请在 MC 百科的对应条目页提交修订。请勿手动修改 TSV 文件，重新生成时会覆盖手动修改的内容。
