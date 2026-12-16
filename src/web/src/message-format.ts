export type JsonValue = string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };
type Container = JsonValue[] | { [key: string]: JsonValue };

interface Entry {
  number: string;
  role: string;
  body: string;
}

type ParsedMessage =
  | { kind: 'json'; prefix: string; data: Container }
  | { kind: 'transcript'; prefix: string; entries: Entry[]; suffix: string }
  | { kind: 'text' };

export function parseMessage(text: string): ParsedMessage {
  const start = /^>{3,}[ \t]+([^\n]+?)[ \t]+START[^\S\n]*$/m.exec(text);
  const offset = start ? start.index + start[0].length : 0;
  const rest = text.slice(offset);
  const escapedLabel = start ? start[1]!.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') : '';
  const end = start ? new RegExp(`^>{3,}[ \\t]+${escapedLabel}[ \\t]+END[^\\S\\n]*$`, 'm').exec(rest) : null;
  if ((start && end) || /^\s*\[\d+\] /.test(text)) {
    const body = rest.slice(0, end?.index);
    const headers = [...body.matchAll(/^\[(\d+)\] (?:(?!(?:user|assistant|tool [\w.-]+ (?:call|result)):)[A-Za-z][A-Za-z0-9 _-]*:[^\n]*\n)?(user|assistant|tool [\w.-]+ (?:call|result)): */gm)];
    if (headers.length && !body.slice(0, headers[0]!.index).trim()) {
      return {
        kind: 'transcript',
        prefix: text.slice(0, start?.index ?? 0).trim(),
        entries: headers.map((header, i) => ({
          number: header[1]!,
          role: header[2]!,
          body: body.slice(header.index! + header[0].length, headers[i + 1]?.index).trim(),
        })),
        suffix: end ? rest.slice(end.index + end[0].length).trim() : '',
      };
    }
  }

  const trimmed = text.trimEnd();
  if (/[}\]]$/.test(trimmed)) {
    const candidate = /^[ \t]*[\[{]/m.exec(trimmed);
    if (candidate) {
      try {
        const data: Container = JSON.parse(trimmed.slice(candidate.index));
        return { kind: 'json', prefix: text.slice(0, candidate.index).trim(), data };
      } catch { /* Prose and code examples can also start with brackets. */ }
    }
  }
  return { kind: 'text' };
}
