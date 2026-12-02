# 困困输入法 · Quicker 动作

**困困输入法（KunKunIME）是一款开源的拼音与英文输入法**，支持全拼、小鹤双拼和英文补全，个人词库与设置默认保存在本机。可以用 AI 对话给一部小说建立人名词库、批量加词或调整输入设置。Windows 和 Android 的下载入口在同一发布页。[查看各平台下载](https://github.com/shuimowang/KunKunIME/releases/latest)

项目基于清风输入法（WindInput）独立维护，应用源码采用 [GPL-3.0-or-later 许可证](https://github.com/shuimowang/KunKunIME/blob/main/LICENSE)。从长句怎样切词、候选怎样排序，到词库管理界面怎样实现，都可以在 GitHub 上查看，也可以自行编译 Windows 版。

[查看 GitHub 源码](https://github.com/shuimowang/KunKunIME) · [从源码构建](https://github.com/shuimowang/KunKunIME#%E4%BB%8E%E6%BA%90%E7%A0%81%E6%9E%84%E5%BB%BA) · [组件与词库的来源和许可](https://github.com/shuimowang/KunKunIME/blob/main/ORIGINS.md)

[在 Quicker 安装动作](https://getquicker.net/Sharedaction?code=97a34a52-d2fd-4505-ab9b-0961e7718c53) · [手动下载动作 JSON](https://111.229.149.25/public/share/5KrzfvBkWjZPTnTEFXtodg) · [下载 Windows x64 程序包](https://111.229.149.25/public/share/jfCuwf2kHFPWzWWmUUTzdQ)

## 用 AI 助手管理词库

在困困输入法的设置左栏打开 **AI 助手 MCP**，或者搜索 **MCP**，即可复制 Codex 接入命令或其他客户端需要的 JSON。连好后可以先问“用困困输入法查看每页有几个候选词”，再按需管理词库和设置。[可用工具与示例](../docs/MCP.md)

Windows v0.1.14 修复了部分 MCP 客户端读取服务信息和工具列表时的连接失败。已安装旧版的用户请先更新困困输入法，再在 AI 客户端中重新连接。

## 第一次使用

在 Windows x64 上使用 Quicker 2.3.51 或更新版本。点击上方「在 Quicker 安装动作」。如果手动下载了动作 JSON，在 Quicker 面板右键目标场景标签，选「导入动作到此场景」，再选中该文件。

点面板里的「困困输入法」。首次使用可点 **「下载并打开」** 获取 Windows 正式版。动作会核实安装包版本、大小和 SHA-256。也可以点 **「选择已有程序」**，选中解压目录里的 `KunKunIME.exe`。Quicker 文本窗口置顶后仍可继续输入拼音、查看候选并选词。

## 语音输入

**Quicker 用户安装本动作后，就可以在困困输入法里用语音输入。** 使用 Windows v0.1.18 或以上版本及新版动作，打开 **设置 → 语音输入**，点 **「使用 Quicker 动作」**。在 **「更改触发键」** 选择轻点右 Ctrl 或左 Ctrl＋Win，把焦点移入 **「试说一句」** 即可体验。平时在记事本、聊天框等应用中，轻点所选快捷键即可开始听写。普通点击 Quicker 面板上的动作会打开词库。

例如角色叫「沈砚」，Quicker 把这句话识别成「沈燕推开了门」。只要个人词库有「沈砚」，困困就可以提示这个写法。记事本中的候选窗默认高亮原文，按空格保留，按数字或点击候选改选，按 Esc 取消整段。多个名字可以逐处确认。

![试说框显示沈燕推开了门，校对建议可保留沈燕或改为沈砚](https://files.getquicker.net/_userFiles/743590/PanelBackground_20261202053537_reviewed-image.png)

Quicker 在线识别语音，首次使用时会提示登录并确认上传录音。困困收到文字后在本机查词库。个人拼音主词库和分库默认用于校对，要排除某本词库，可在「词库管理 → 拼音」选中它，取消「用于语音输入」。

如需自定义，可以在同页修改「运行命令」。默认安装路径的 Quicker 命令如下。

```text
"C:\Program Files\Quicker\QuickerStarter.exe" -c120 "runaction:97a34a52-d2fd-4505-ab9b-0961e7718c53?voice"
```

`-c120` 让 QuickerStarter 最长等待 120 秒，把动作结果写入标准输出。也可以填写自己的听写程序及参数，让它在完成时把 UTF-8 识别文本写到标准输出。取消听写时正常退出并留空即可。[Quicker 官方命令行说明](https://getquicker.net/KC/Manual/Doc/quicker-starter)

配套动作使用单行 `KKVOICE/2:` 加原文 UTF-8 字节的标准 Base64 作为返回格式，取消时仅返回前缀。这样即使 Windows 控制台使用 GBK 等本地编码，中文、表情和生僻字也能完整传回困困。

## 已经安装了困困输入法

动作会优先找到 Windows 已注册的困困输入法，也能识别你在动作里选过或下载过的程序。它会读取这份 `KunKunIME.exe` 的实际版本，并检查 Windows 正式版。版本已是最新时直接打开主词库。

发现新版时，提示里会同时显示本机版本和可升级版本。点 **「一键升级」**，动作会下载完整 ZIP，核对文件大小和 SHA-256，在原安装目录更新后打开词库。正在运行的输入服务会先保存数据，升级后自动启动。个人设置、个人词库和便携数据会保留。点 **「稍后打开词库」** 可直接使用当前版本。

从 v0.1.12 起，打开 **设置 → 关于** 即可自动检查最新 Windows 正式版，页首的 **困困输入法 GitHub 主页** 可直达项目源码。同页的 **卸载困困输入法…** 会打开卸载向导，默认保留个人词库与设置，也可以勾选一并清除。

要在记事本、聊天框等应用里输入自己的词，先在软件中点「注册输入法」，按 Windows 提示确认，再按 **Win + 空格** 选择「困困输入法」。

希望登录 Windows 后优先使用困困时，打开 **输入规则 → 默认状态**，点击 **设为默认输入法**。

## 给小说人物单建词库

在「词库管理」选择「拼音」，点击 **「新建词库…」**，用书名命名。已有作品词库时，点中它即可。只加一个名字可以点 **「添加词条」**；一整份名单可以保存成 UTF-8 文本，每行一个名字。

```text
沈砚
沈彦
沈晏
```

选中自己的作品词库，点右上角 **「批量导入…」**。选择名单文件后，确认弹窗里的「目标词库」是这部作品，再点 **「确定」**。软件会按当前方案生成编码，已有的同码同词保留原权重。

![向已有的「小说人名」词库追加三个人名](images/v0.1.13-append-names.png)

这三个名字的拼音都是 `shen yan`，在词表中各占一行。清理时逐行勾选，再点 **「删除所选…」** 确认一次，同一码下的其他人名继续保留。

![「小说人名」词表中的同码候选](images/v0.1.13-names.png)

遇到切词或候选排序问题，可以附上「输入的拼音、想打的词、实际出现的候选」，方便复现。[到 GitHub 反馈问题](https://github.com/shuimowang/KunKunIME/issues)
