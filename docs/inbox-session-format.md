# 外部会话文件投递约定

外部程序把一条完整会话写成 UTF-8 JSON，投递到拾遗的 inbox。默认目录是 `~/.shiyi/inbox/`，可以用 `shiyi status` 查看本机实际目录。设置 `SHIYI_INBOX` 可以指定目录，自定义 `SHIYI_HOME` 时默认使用它下面的 `inbox/`。文件以 `.shiyi.json` 结尾，拾遗据此选用本格式的解析器。

## 文件示例

文件名可以是 `external-session-42.shiyi.json`。

```json
{
  "source": "external",
  "id": "session-42",
  "title": "构建配置排查",
  "messages": [
    { "role": "user", "content": "如何确认当前 Node 版本？" },
    { "role": "assistant", "content": "运行 node -v 查看当前生效版本。" }
  ]
}
```

| 字段 | 约定 |
| --- | --- |
| `source` | 必填。非空字符串。冒号是来源和会话 ID 的分隔符，来源名中请使用连字符或其他字符。例如 `external`。外部程序可以使用自己的来源名，拾遗按该值分类。 |
| `id` | 必填。来源内唯一的非空字符串。同一条会话每次使用相同的值。 |
| `messages` | 必填。按发生顺序排列的完整消息数组，至少一条。每条包含 `role`（`user` 或 `assistant`）和字符串 `content`，支持 Markdown。 |
| `title`、`project` | 可选。缺少标题时从会话正文生成摘要标题。 |
| `startedAt`、`endedAt`、消息的 `createdAt` | 可选。使用带时区的 ISO 8601 时间。 |

## 投递与更新

1. 先在 inbox 中写隐藏临时文件，例如 `.external-session-42.tmp`。写完并关闭后，在同一目录重命名为 `external-session-42.shiyi.json`，此时拾遗可以读取。
2. 会话有新消息或修订时，沿用原文件名、`source` 和 `id`，再次投递完整会话。拾遗沿用现有的 `source:id` 会话标识，同一会话保留同一条分享链接。
3. 同一会话以最后一次成功导入的内容为准。重复投递同一内容，列表仍只有一条会话；重新投递旧内容会恢复为旧内容。导出方依次发布当前内容即可。

## 拾遗的处理

- 后台监听 inbox 顶层的 `*.shiyi.json`。启动时扫描已有文件，运行中接收新文件和替换事件。手动运行 `shiyi sync` 也能处理积存文件。
- 按上述格式校验整份文件，转换成现有会话模型，在一次事务内更新会话、消息和全文索引。来源名直接用于列表、搜索筛选和分享链接恢复。刷新拾遗页面即可看到新来源。
- 入库成功后将本次读取的文件移到现有 `inbox/imported/`。监听和手动扫描同时发现同一文件时只处理一次。导入过程中若已有同名新文件投递，则留给下一次处理。
- 格式错误时，保留原文件并报告文件名和错误字段，库里已有内容保持原样。修正文件并重新投递即可。

## 启用与手动导入

运行 `shiyi serve`，或启用新版 macOS 后台服务，即可自动接收文件。已安装旧版服务的机器，在项目目录重新运行 `cargo build --release --locked` 和 `pnpm exec tsx src/cli/index.ts service enable` 以更新后台程序。原生服务每两秒检查一次投递目录。

一次性导入目录外的文件可运行 `shiyi import /path/to/example.shiyi.json`。直接导入保留指定文件，投递到 inbox 的文件由拾遗归档。

## 验收

把上面的示例在后台启动前放入 inbox，启动后应能在 `external` 分类中看到会话并搜到“Node 版本”。随后在后台运行时给同一会话增加一条消息，重新投递两次，原分享链接应显示三条消息，列表里仍只有一条会话。再投递一份缺少 `messages` 的文件，应看到校验错误，并仍能打开上一次成功导入的内容。
