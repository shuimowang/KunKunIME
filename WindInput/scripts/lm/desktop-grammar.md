# 重建 Windows 随包拼音模型

`wanxiang-desktop.gram` 用于 Windows 全拼和双拼的整句候选排序。程序包内自带模型，运行时可离线使用。移动端使用原有轻量模型。

## 输入和筛选方法

从 amzxyz 的万象简体 LTS 中筛选条目，输出保留原始分值，模型遵循 CC BY 4.0。先保留轻量版与本次 LTS 共有的 515,817 条搭配，再纳入三份语料中实际出现且 LTS 已收录的搭配。构建工具在连续汉字内匹配 2 至 6 字的片段，也保留 1 至 3 个汉字的句末匹配。相同搭配只计一次。[万象 LTS](https://github.com/amzxyz/rime-wanxiang-data/releases/tag/LTS)

| 构建输入 | SHA-256 |
|---|---|
| 本仓 `WindInput/data/schemas/pinyin/grammar/wanxiang-mini.gram` | `c85801930ab5703d28472f86153f37a367287156ef70a523c5a4fb07f6a95147` |
| [2026-11-18 简体 LTS](https://github.com/amzxyz/rime-wanxiang-data/releases/download/LTS/wanxiang-lts-zh-hans.gram) | `e9ddd501b7d536bc5ea1346f8f900ae49a719a05be349e0a17cb27e717143ca5` |
| [darts-clone 的 darts.h](https://raw.githubusercontent.com/s-yata/darts-clone/87b71afd6cf784953e3c08f24c64203397f3b724/include/darts.h) | `acfb9cb7522d4c6a6f6099b981f7f12edb17a9b77fe33b3d38da9c20cd77301a` |

筛选语料来自 Tatoeba 贡献者的 89,368 句普通话例句、莱比锡大学语料库的 10 万条中文网页句子和 10 万条新闻句子。每份归档的来源、归属、指定成员、压缩包和规范化文本摘要均记录在 [desktop-corpora.json](desktop-corpora.json)。上游会替换 LTS 文件和 Tatoeba 周更导出，重建同一版本时需使用与表中摘要一致的历史文件。

## 在 Windows 上重建

在 x64 Visual Studio 开发者 PowerShell 中进入本目录。使用 Python 3.11 或更新版本。将摘要相符的 `darts.h` 和 `wanxiang-lts-zh-hans.gram` 放入工作目录 `$work`。选择可写的 ASCII 路径，供 MSVC 创建链接响应文件。

```powershell
$work = [IO.Path]::GetFullPath('../../../artifacts/desktop-grammar')
$grammar = Resolve-Path -LiteralPath '../../data/schemas/pinyin/grammar'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$env:TEMP = $work
$env:TMP = $work
python prepare_desktop_corpus.py --cache "$work/archives" --output "$work/text"
cl /nologo /O2 /EHsc /std:c++17 /I"$work" medium_grammar.cc /Fo"$work/medium_grammar.obj" /Fe"$work/medium_grammar.exe"
& "$work/medium_grammar.exe" "$grammar/wanxiang-mini.gram" "$work/wanxiang-lts-zh-hans.gram" "$work/wanxiang-desktop.gram" "$work/text/tatoeba.txt" "$work/text/web.txt" "$work/text/news.txt"
Get-FileHash -Algorithm SHA256 -LiteralPath "$work/wanxiang-desktop.gram"
```

已有原始归档时，可在制备语料的命令末尾加 `--offline`。程序会核验摘要。Linux 上可用 `c++ -O2 -std=c++17 -I/path/to/darts/include medium_grammar.cc -o medium_grammar` 编译同一工具。

当前模型含 1,854,743 条搭配，文件大小为 16,635,948 字节（15.87 MiB），SHA-256 为 `aba806d41107200d7b407febf4cf38694e581868bfdcf28f5a3869705218aa06`。
