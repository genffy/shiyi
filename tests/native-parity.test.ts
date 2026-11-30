import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { it, expect } from 'vitest';
import { ShiYiDb } from '../src/core/db.js';
import { AntigravityAdapter } from '../src/core/sources/antigravity.js';
import { ClaudeCodeAdapter } from '../src/core/sources/claude-code.js';
import { CodexAdapter } from '../src/core/sources/codex.js';
import { GeminiCliAdapter } from '../src/core/sources/gemini-cli.js';
import { ZcodeAdapter } from '../src/core/sources/zcode.js';
import Database from 'better-sqlite3';

const binary = process.env.SHIYID_TEST_BIN;
it.skipIf(!binary)('native import matches the five TypeScript adapters in a shared database', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(),'shiyi-parity-'));
  const ts = new ShiYiDb(':memory:');
  const db = path.join(root,'output.sqlite');
  const time = '2026-10-10T01:02:03.000Z';
  const input = (relative: string, rows: unknown[], jsonl = true) => {
    const file = path.join(root,relative);
    fs.mkdirSync(path.dirname(file),{recursive:true});
    fs.writeFileSync(file,jsonl ? rows.map((row)=>JSON.stringify(row)).join('\n') : JSON.stringify(rows[0]));
    return file;
  };
  try {
    const claude = input('.claude/projects/p/claude.jsonl', [
      {type:'user',timestamp:time,message:{content:'read the file'}},
      {type:'assistant',timestamp:time,message:{content:[{type:'text',text:'done'},{type:'tool_use',name:'Read',input:{file_path:'abc'}}]}}
    ]);
    const codex = input('.codex/sessions/rollout-2026-01-01T01-02-03-sid.jsonl', [
      {type:'session_meta',payload:{cwd:'/test'}},
      {type:'event_msg',timestamp:time,payload:{type:'user_message',message:'review code'}},
      {type:'response_item',timestamp:time,payload:{type:'function_call',name:'exec',arguments:'{"cmd":"build"}'}},
      {type:'response_item',timestamp:time,payload:{type:'message',role:'assistant',content:[{type:'output_text',text:'built'}]}}
    ]);
    const gemini = input('.gemini/tmp/p/chats/g.json',[{sessionId:'gemini',messages:[{type:'user',timestamp:time,content:'hi'},{type:'model',timestamp:time,content:'hello'}]}],false);
    const ag = input('.gemini/antigravity/brain/a/.system_generated/logs/transcript.jsonl',[
      {step_index:0,type:'USER_INPUT',created_at:time,content:'<USER_REQUEST>hello</USER_REQUEST>'},
      {step_index:1,type:'PLANNER_RESPONSE',created_at:time,content:'response',thinking:'checking',tool_calls:[{name:'read',args:{AbsolutePath:'/x'}}]}
    ]);
    const zfile = path.join(root,'.zcode/cli/db/db.sqlite');
    fs.mkdirSync(path.dirname(zfile),{recursive:true});
    const z = new Database(zfile);
    z.exec(`CREATE TABLE session(id,title,directory,time_created,time_updated,parent_id);
      CREATE TABLE message(id,session_id,data,time_created,sequence);
      CREATE TABLE part(id,message_id,session_id,data,time_created,sequence);
      INSERT INTO session VALUES('z','Title','/p',1700000000000,1700000000001,NULL);
      INSERT INTO message VALUES('m','z','{"role":"assistant"}',1700000000000,1);
      INSERT INTO part VALUES('p','m','z','{"type":"text","text":"review"}',1700000000000,1);`);
    z.close();
    const sources = [[new ClaudeCodeAdapter(),claude],[new CodexAdapter(),codex],[new GeminiCliAdapter(),gemini],
      [new AntigravityAdapter(),ag],[new ZcodeAdapter(zfile),zfile+'#z']] as const;
    for (const [adapter,file] of sources) ts.upsertSession((await adapter.parseFile(file))!);
    execFileSync(binary!,['sync','--source-home',root,'--db',db],{env:{...process.env,SHIYI_HOME:path.join(root,'shiyi')}});
    const native = new ShiYiDb(db);
    try {
      for (const sql of [
        'SELECT id,title,project,started_at,ended_at,message_count FROM sessions ORDER BY id',
        'SELECT session_id,seq,role,content,created_at,thinking,tool_calls_json FROM messages ORDER BY session_id,seq',
        'SELECT session_id,title,body FROM sessions_fts ORDER BY session_id'
      ]) expect(native.db.prepare(sql).all()).toEqual(ts.db.prepare(sql).all());
      const source = new Database(zfile);
      try {
        // A hidden child session remains in the source table.
        source.prepare("UPDATE session SET parent_id='parent' WHERE id='z'").run();
        const sync = () => execFileSync(binary!, ['sync','--source-home',root,'--db',db], {env:{...process.env,SHIYI_HOME:path.join(root,'shiyi')}});
        sync();
        expect(native.getSession('zcode:z')?.origin_status).toBe('present');
        source.prepare("DELETE FROM session WHERE id='z'").run();
        sync();
        expect(native.getSession('zcode:z')?.origin_status).toBe('deleted');
        expect(native.getMessages('zcode:z')[0]?.content).toBe('review');
      } finally { source.close(); }
    } finally { native.close(); }
  } finally {ts.close();fs.rmSync(root,{recursive:true,force:true});}
});
