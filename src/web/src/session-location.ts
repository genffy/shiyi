import { SOURCE_LABELS, type SourceId } from './api.js';

export function readLocation() {
  const params = new URLSearchParams(window.location.search);
  const source = params.get('source');
  return {
    source: source && Object.hasOwn(SOURCE_LABELS, source) ? source as SourceId : null,
    selected: params.get('session'),
    revision: params.get('revision') ?? '',
    privacy: params.get('privacy') === '1',
  };
}

export function locationUrl(state: ReturnType<typeof readLocation>) {
  const url = new URL(window.location.href);
  const params = { source: state.source, session: state.selected, revision: state.selected && state.revision, privacy: state.privacy ? '1' : null };
  for (const [name, value] of Object.entries(params)) {
    if (value) url.searchParams.set(name, value);
    else url.searchParams.delete(name);
  }
  return url.href;
}
