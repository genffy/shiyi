import { useMemo, useState, type ReactNode } from 'react';
import { marked } from 'marked';
import DOMPurify from 'dompurify';
import { parseMessage, type JsonValue } from './message-format.js';

marked.setOptions({ gfm: true, breaks: true });

export function Markdown({ text }: { text: string }) {
  const html = useMemo(() => DOMPurify.sanitize(marked.parse(text, { async: false })), [text]);
  return <div className="md" dangerouslySetInnerHTML={{ __html: html }} />;
}

function Fold({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return <details className="message-fold" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary><span>{label}</span>{hint && <small>{hint}</small>}</summary>
    {open && <div className="fold-body">{children}</div>}
  </details>;
}

function Raw({ text }: { text: string }) {
  return <pre className="message-raw">{text}</pre>;
}

function JsonFields({ value }: { value: JsonValue }) {
  const [limit, setLimit] = useState(30);
  if (value === null || typeof value !== 'object') {
    return typeof value === 'string' ? <Markdown text={value} /> : <code>{String(value)}</code>;
  }
  const fields = Object.entries(value);
  if (!fields.length) return <code>{Array.isArray(value) ? '[]' : '{}'}</code>;
  return <div className="json-fields">{fields.slice(0, limit).map(([key, child]) => {
    const label = Array.isArray(value) ? `[${key}]` : key;
    if ((child && typeof child === 'object') || (typeof child === 'string' && (child.length > 160 || child.includes('\n')))) {
      const hint = typeof child === 'string' ? child.slice(0, 75) : `${Object.keys(child).length} 项`;
      return <Fold key={key} label={label} hint={hint}><JsonFields value={child} /></Fold>;
    }
    return <div className="json-field" key={key}><b>{label}</b><span>{typeof child === 'string' && !child ? '""' : String(child)}</span></div>;
  })}{fields.length > limit && <button className="text-action" onClick={() => setLimit(limit + 30)}>显示更多字段</button>}</div>;
}

// Shell output can contain several independent JSON values, one per line.
function ToolOutput({ text }: { text: string }) {
  const parts: ReactNode[] = [];
  let plain: string[] = [];
  function flush() {
    if (plain.length) parts.push(<Raw key={parts.length} text={plain.join('\n')} />);
    plain = [];
  }
  for (const line of text.split('\n')) {
    if (/^\s*[\[{]/.test(line)) {
      const parsed = parseMessage(line);
      if (parsed.kind === 'json') {
        flush();
        parts.push(<JsonFields key={parts.length} value={parsed.data} />);
        continue;
      }
    }
    plain.push(line);
  }
  flush();
  return <div className="json-fields">{parts}</div>;
}

export function MessageContent({ text }: { text: string }) {
  const parsed = useMemo(() => parseMessage(text), [text]);
  if (parsed.kind === 'text') return <Markdown text={text} />;
  let content: ReactNode;
  if (parsed.kind === 'json') {
    const primary = Array.isArray(parsed.data) ? undefined : [parsed.data.instruction, parsed.data.summary, parsed.data.rationale].find(value => typeof value === 'string' && value.trim());
    content = <>
      {typeof primary === 'string' && <Markdown text={primary} />}
      {parsed.prefix && <Fold label="提示词"><Markdown text={parsed.prefix} /></Fold>}
      {primary || parsed.prefix ? <Fold label="结构化数据" hint={`${Object.keys(parsed.data).length} 项`}><JsonFields value={parsed.data} /></Fold>
        : <JsonFields value={parsed.data} />}
    </>;
  } else {
    content = <>
      {parsed.prefix && <Fold label="记录上下文"><Raw text={parsed.prefix} /></Fold>}
      <div className="transcript">{parsed.entries.map((entry, i) => {
        if (entry.role.startsWith('tool ')) {
          const [, name, kind] = entry.role.split(' ');
          return <Fold key={i} label={`${name} · ${kind === 'call' ? '工具调用' : '工具结果'}`} hint={entry.body.split('\n', 1)[0]?.slice(0, 90)}>
            {kind === 'result' ? <ToolOutput text={entry.body} /> : <Raw text={entry.body} />}
          </Fold>;
        }
        return <div className="transcript-turn" key={i}><b>{entry.role === 'user' ? '用户' : '助手'} · {entry.number}</b><Markdown text={entry.body} /></div>;
      })}</div>
      {parsed.suffix && <Fold label="后续上下文"><Raw text={parsed.suffix} /></Fold>}
    </>;
  }
  return <div className="structured-message">{content}<Fold label="完整原文"><Raw text={text} /></Fold></div>;
}
