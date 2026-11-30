# 后台同步本机复测

在 macOS 项目根目录运行下列命令。脚本在 `.shiyi/review/` 下为每次运行生成独立目录。源文件、源数据库、拾遗数据库和守护进程都属于本轮试验。运行结束后试验进程退出，数据库和报告可继续查看。

```sh
cargo build --release --locked
python3 scripts/review-background-sync.py
```

## Case 和验收标准

| 操作 | Review 时检查什么 |
|---|---|
| 启动 release 进程，回填 251 个合成 Codex 会话 | 首次回填耗时记录在 `baseline_imported` 事件中。 |
| 在同一轮追加一条 Codex JSONL 消息，提交一条 ZCode WAL 消息，重复 24 轮 | 脚本只读查询 FTS，按唯一标记确认消息可搜索才开始下一轮。对两种来源分别计算 P50、P95 和最大延迟。设计目标为小会话 P95 ≤ 3 秒。 |
| 把 Codex 测试会话移入归档目录，再删除归档文件和 ZCode 源表中的测试会话 | 同一 Codex 会话出现 `archived`，删除后进入 `pending`。ZCode 确认缺行后出现 `deleted`。 |
| 保持空闲，默认 90 秒，每 5 秒采样一次进程 | CPU 取累计进程 CPU 时间差除以实际经过时间，以单核为 100%。RSS 取样本的最小值和最大值。短窗结果用于版本间对照。 |
| 停止服务，写入一个新会话，重启并等待补收，再全量同步和增量同步各一次 | 离线创建的会话可检索。Codex 两次核对后标记 `removed`。原 Codex、ZCode 会话分别保留 25、24 条消息，最后的唯一标记仍能搜索；再同步导入数为 0，SQLite 完整性检查为 `ok`。 |

本轮的 `report.md` 是结果摘要，`result.json` 记录代码版本、二进制 SHA-256 和汇总数据，`events.jsonl` 保留逐轮延迟和资源样本。`daemon.log` 可用于判断原生监听注册是否失败并转为轮询。两种来源同轮写入，结果衡量混合负载下的端到端延迟。测试只在确认对应轮次已入库后执行删除。

## 过段时间复核

进入脚本打印的结果目录后，用只读查询直接验证保存的会话。下列语句适用于带 FTS5 的 SQLite CLI。

```sh
sqlite3 -readonly -header -column shiyi.db <<'SQL'
SELECT s.id, origin_status, count(m.id) AS saved_messages
FROM sessions AS s
JOIN session_source_status AS o ON s.id = o.session_id
JOIN messages AS m ON s.id = m.session_id
WHERE s.id IN ('codex:review', 'zcode:review')
GROUP BY s.id, origin_status;

SELECT session_id FROM sessions_fts WHERE sessions_fts MATCH '"codexmarker000023"';
SELECT session_id FROM sessions_fts WHERE sessions_fts MATCH '"zcodemarker000023"';
SQL
```

在同一机器上比较新版本时，用相同的轮数和空闲时长重跑。设计稿中的 30 分钟空闲观察可用 `python3 scripts/review-background-sync.py --rounds 24 --idle-seconds 1800` 复现。若调整轮数，最后一个标记的数字是轮数减一。
