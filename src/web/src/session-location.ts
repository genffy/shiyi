export function readLocation() {
  const params = new URLSearchParams(window.location.search);
  const source = params.get('source');
  return {
    source: source || null,
    selected: params.get('session'),
    revision: params.get('revision') ?? '',
    privacy: params.get('privacy') === '1',
  };
}

export function locationUrl(state: ReturnType<typeof readLocation>) {
  const url = new URL(window.location.href);
  if (state.privacy) {
    url.search = '?privacy=1';
    url.hash = '';
    return url.href;
  }
  const params = { source: state.source, session: state.selected, revision: state.selected && state.revision, privacy: null };
  for (const [name, value] of Object.entries(params)) {
    if (value) url.searchParams.set(name, value);
    else url.searchParams.delete(name);
  }
  return url.href;
}
