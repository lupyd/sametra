import { useEffect, useState } from 'preact/hooks';
import { tick } from '../lib/state.js';
import { Offline } from '../lib/api.js';

/** Load data for a view; re-runs when deps change and on background ticks. */
export function useLoad(fn, deps) {
  const [s, set] = useState({ data: null, error: null });
  const t = tick.value;
  const key = JSON.stringify(deps);
  useEffect(() => {
    let live = true;
    // an unreachable node is shown once, by the connection banner; the view keeps
    // what it has and reloads when the node is back
    fn().then((data) => live && set({ data, error: null }), (error) => live && set((p) => ({ data: p.data, error: error instanceof Offline ? p.error : error })));
    return () => (live = false);
  }, [key, t]);
  // drop stale data when navigating to a different resource
  useEffect(() => set({ data: null, error: null }), [key]);
  return s;
}

/** A long list, a page at a time. `load(last, have)` fetches a page: the first
 *  when `last` is null, else the one after `last` (the previous response) given
 *  `have` items so far. `pick(response)` is its items and `key(item)` tells them
 *  apart. The first page refreshes on background ticks; pages you asked for stay.
 *  Returns { items, more, error, busy, loadMore, first }. */
export function usePages(load, pick, key, deps) {
  const [s, set] = useState({ pages: [], error: null, busy: false });
  const t = tick.value;
  const k = JSON.stringify(deps);
  useEffect(() => set({ pages: [], error: null, busy: false }), [k]);
  useEffect(() => {
    let live = true;
    load(null, 0).then(
      (first) => live && set((p) => ({ ...p, pages: [first, ...p.pages.slice(1)], error: null })),
      (error) => live && set((p) => ({ ...p, error: error instanceof Offline ? p.error : error })),
    );
    return () => (live = false);
  }, [k, t]);
  const seen = new Set();
  const items = [];
  for (const pg of s.pages) for (const it of pick(pg)) if (!seen.has(key(it))) { seen.add(key(it)); items.push(it); }
  const last = s.pages.at(-1);
  const more = !!last && !!last.more;
  const loadMore = async () => {
    if (s.busy || !more) return;
    set((p) => ({ ...p, busy: true }));
    try {
      const next = await load(last, items.length);
      set((p) => ({ ...p, pages: [...p.pages, next], busy: false }));
    } catch (error) {
      set((p) => ({ ...p, busy: false, error }));
    }
  };
  return { items, more, error: s.error, busy: s.busy, loadMore, first: s.pages[0] || null };
}
