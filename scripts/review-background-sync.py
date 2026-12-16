#!/usr/bin/env python3
"""Run a bounded, synthetic macOS collector trial and preserve its evidence."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import sqlite3
import statistics
import subprocess
import tempfile
import time
from datetime import datetime, timezone

ROOT = Path(__file__).resolve().parents[1]


def now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def codex_row(text):
    return json.dumps({"type": "event_msg", "timestamp": now(),
                       "payload": {"type": "user_message", "message": text}}) + "\n"


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def percentiles(samples):
    return {"samples": len(samples), "p50_s": round(statistics.median(samples), 3),
            "p95_s": round(sorted(samples)[math.ceil(.95 * len(samples)) - 1], 3),
            "max_s": round(max(samples), 3)}


def resources(pid):
    values = subprocess.check_output(
        ["ps", "-p", str(pid), "-o", "rss=", "-o", "time="], text=True).split()
    cpu = 0.0
    for field in values[1].split(":"):
        cpu = cpu * 60 + float(field)
    return int(values[0]) / 1024, cpu


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=24)
    parser.add_argument("--idle-seconds", type=int, default=90)
    args = parser.parse_args()
    if args.rounds < 1 or args.idle_seconds < 62:
        parser.error("use at least one round and 62 idle seconds for deletion confirmation")
    binary = ROOT / "target/release/shiyid"
    outdir = ROOT / ".shiyi/review"
    outdir.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix=datetime.now().strftime("%Y%m%d-%H%M%S-"), dir=outdir))
    print(out, flush=True)
    home, db = out / "sources", out / "shiyi.db"
    active, archive = home / ".codex/sessions", home / ".codex/archived_sessions"
    active.mkdir(parents=True)
    archive.mkdir(parents=True)
    for n in range(250):
        (active / f"seed-{n}.jsonl").write_text(codex_row(f"baseline session {n}"))
    source = active / "review.jsonl"
    source.write_text(codex_row("initial conversation"))
    zfile = home / ".zcode/cli/db/db.sqlite"
    zfile.parent.mkdir(parents=True)
    z = sqlite3.connect(zfile)
    z.executescript("""
        PRAGMA journal_mode=WAL;
        CREATE TABLE session(id TEXT PRIMARY KEY,title,directory,time_created,time_updated,parent_id);
        CREATE TABLE message(id TEXT PRIMARY KEY,session_id,data,time_created,sequence);
        CREATE TABLE part(id TEXT PRIMARY KEY,message_id,session_id,data,time_created,sequence);
        INSERT INTO session VALUES('review','SQLite case','/fixture',1700000000000,1700000000000,NULL);
    """)
    env = dict(os.environ, SHIYI_HOME=str(out / "data"), SHIYI_INBOX=str(out / "data/inbox"))
    command = [str(binary), "--db", str(db), "--source-home", str(home)]
    evidence = {"started": now(), "commit": subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(), "machine": platform.machine(),
        "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(), "events": [], "rounds": args.rounds}
    daemon = None
    connection = None
    log = (out / "daemon.log").open("w")

    def record(stage, **data):
        row = {"time": now(), "stage": stage, **data}
        evidence["events"].append(row)
        with (out / "events.jsonl").open("a") as f:
            print(json.dumps(row), file=f)
        print(stage, flush=True)

    def start():
        return subprocess.Popen(command + ["watch"], env=env, stdout=log, stderr=log)

    def stop():
        if daemon and daemon.poll() is None:
            daemon.terminate()
            try:
                daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()

    def sync(*options):
        result = subprocess.run(command + ["sync", *options], env=env, capture_output=True,
                                text=True, check=True, timeout=60)
        data = json.loads(result.stdout)
        if data["failed"]:
            raise RuntimeError(f"sync failed: {data}")
        return data

    def scalar(query, *params):
        return connection.execute(query, params).fetchone()[0]

    def until(fn, limit=30):
        deadline = time.monotonic() + limit
        while time.monotonic() < deadline:
            if daemon.poll() is not None:
                raise RuntimeError(f"collector exited: {daemon.returncode}")
            if fn():
                return time.monotonic()
            time.sleep(.05)
        raise TimeoutError(f"condition unmet after {limit}s")

    def searchable(sid, token):
        return scalar("SELECT count(*) FROM sessions_fts WHERE session_id=? AND sessions_fts MATCH ?",
                      sid, '"' + token + '"') == 1

    def state(sid):
        row = connection.execute("SELECT origin_status FROM session_source_status WHERE session_id=?", (sid,)).fetchone()
        return row and row[0]

    try:
        t0 = time.monotonic()
        daemon = start()
        until(lambda: db.exists() and db.stat().st_size > 0)
        connection = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
        until(lambda: scalar("SELECT count(*) FROM sqlite_master WHERE name='sessions'") == 1)
        until(lambda: scalar("SELECT count(*) FROM sessions WHERE source='codex'") == 251)
        record("baseline_imported", sessions=251, seconds=round(time.monotonic()-t0, 3))
        samples = {"codex": [], "zcode": []}
        for n in range(args.rounds):
            ctoken, ztoken = f"codexmarker{n:06}", f"zcodemarker{n:06}"
            with source.open("a") as f:
                f.write(codex_row(ctoken))
                f.flush()
                os.fsync(f.fileno())
            cstart = time.monotonic()
            stamp = 1700000000001 + n
            with z:
                z.execute("INSERT INTO message VALUES(?,?,?,?,?)", (str(n), "review", '{"role":"assistant"}', stamp, n))
                z.execute("INSERT INTO part VALUES(?,?,?,?,?,?)", (str(n), str(n), "review", json.dumps(
                    {"type":"text","text":ztoken}), stamp, n))
                z.execute("UPDATE session SET time_updated=? WHERE id='review'", (stamp,))
            zstart = time.monotonic()
            pending = {"codex": (ctoken, cstart), "zcode": (ztoken, zstart)}

            def visible():
                for agent, (token, started) in list(pending.items()):
                    if searchable(agent + ":review", token):
                        samples[agent].append(time.monotonic() - started)
                        del pending[agent]
                return not pending

            until(visible)
            record("append_searchable", round=n+1, codex_s=round(samples["codex"][-1],3),
                   zcode_s=round(samples["zcode"][-1],3))
        evidence["latency"] = {k: percentiles(v) for k,v in samples.items()}
        moved = source.rename(archive / source.name)
        until(lambda: state("codex:review") == "archived")
        record("archived", state=state("codex:review"))
        moved.unlink()
        with z:
            z.execute("DELETE FROM session WHERE id='review'")
        until(lambda: state("codex:review") == "pending" and state("zcode:review") == "deleted")
        record("source_deleted", codex_state="pending", zcode_state="deleted")
        rss, first_cpu = resources(daemon.pid)
        first_time = time.monotonic()
        readings = [rss]
        while (remaining := args.idle_seconds - (time.monotonic() - first_time)) > 0:
            time.sleep(min(5, remaining))
            rss, cpu = resources(daemon.pid)
            readings.append(rss)
            record("idle_sample", rss_mib=rss, cpu_seconds=cpu)
        elapsed = time.monotonic() - first_time
        evidence["idle"] = {"seconds": round(elapsed,1), "cpu_pct_one_core": round(100*(cpu-first_cpu)/elapsed,3),
                            "min_rss_mib": round(min(readings),2), "max_rss_mib": round(max(readings),2)}
        before_sync = state("codex:review")
        stop()
        offline = active / "offline.jsonl"
        offline.write_text(codex_row("offlinecatchup"))
        daemon = start()
        until(lambda: searchable("codex:offline","offlinecatchup"))
        record("restart_caught_up", codex_state_before_restart=before_sync, state_after_restart=state("codex:review"))
        sync("--full")
        repeat = sync()
        for agent, expected, token in [("codex",args.rounds+1,ctoken),("zcode",args.rounds,ztoken)]:
            sid = agent + ":review"
            count = scalar("SELECT count(*) FROM messages WHERE session_id=?", sid)
            if count != expected or not searchable(sid,token):
                raise AssertionError(f"retention failed for {sid} with {count} messages")
            record("retained", agent=agent, expected=expected, actual=count, state=state(sid), token=token)
        if state("codex:review") != "removed" or repeat["imported"] != 0:
            raise AssertionError("unconfirmed removal or redundant import")
        evidence["integrity"] = scalar("PRAGMA integrity_check")
        if evidence["integrity"] != "ok":
            raise AssertionError(evidence["integrity"])
        evidence["retention_passed"] = True
        record("repeat_sync", imported=repeat["imported"])
    except Exception as error:
        evidence["failure"] = repr(error)
        raise
    finally:
        stop()
        log.close()
        z.close()
        if connection:
            connection.close()
        evidence["finished"] = now()
        evidence["watch_fallback_logged"] = "polling sources" in (out/"daemon.log").read_text()
        write_json(out/"result.json", evidence)
        lines = ["# 拾遗常驻同步本机复测", "", f"版本 `{evidence['commit'][:8]}` · {evidence['machine']} · 起止时间为 UTC。",
                 "", f"{evidence['started']} 至 {evidence['finished']}", "",
                 "在独立数据库预置 251 个 Codex 会话。每轮各追加一条 Codex 文件消息和一条 ZCode WAL 消息，每 50 ms 做一次只读全文检索。",
                 "", "| 来源 | 样本 | P50 秒 | P95 秒 | 最慢秒 | 3 秒 P95 目标 |", "|---|---:|---:|---:|---:|---|"]
        for name, metrics in evidence.get("latency",{}).items():
            lines.append(f"| {name} | {metrics['samples']} | {metrics['p50_s']} | {metrics['p95_s']} | {metrics['max_s']} | {'通过' if metrics['p95_s']<=3 else '超标'} |")
        if "idle" in evidence:
            m=evidence["idle"]
            lines.extend(["",f"空闲观察 {m['seconds']} 秒。采集器 CPU 均值为单核的 {m['cpu_pct_one_core']}%，每 5 秒采样的 RSS 范围为 {m['min_rss_mib']} 至 {m['max_rss_mib']} MiB。"])
        for event in evidence["events"]:
            if event["stage"]=="retained":
                lines.extend(["",f"- {event['agent']} 删除源头并重启、全量同步后保留 {event['actual']}/{event['expected']} 条消息，最后一条可搜索。来源状态为 `{event['state']}`。"])
            if event["stage"]=="restart_caught_up":
                lines.extend(["",f"停机期间写入的会话已补收。Codex 删除标记在重启前为 `{event['codex_state_before_restart']}`，重启补扫后为 `{event['state_after_restart']}`。"])
        lines.extend(["",f"数据保留验收：{'通过' if evidence.get('retention_passed') else '未通过'}。详见同目录 events.jsonl、result.json 和 shiyi.db。",
                      "", "再次运行 `python3 scripts/review-background-sync.py` 会生成独立结果目录。加 `--idle-seconds 1800` 可采集 30 分钟空闲资源。"])
        if "failure" in evidence:
            lines.extend(["",evidence["failure"]])
        (out/"report.md").write_text("\n".join(lines)+"\n")


if __name__ == "__main__":
    main()
