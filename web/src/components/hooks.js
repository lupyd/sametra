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
