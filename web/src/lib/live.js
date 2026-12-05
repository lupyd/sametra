// Live updates: a subscription on the node's relay (a WebSocket on the same
// port). When anything that changes what's on screen arrives (a post, a rating,
// a profile, a request), the views refresh at once instead of at the next
// background tick. Reconnects with backoff; the 6 s background refresh stays as
// the fallback.
import * as P from './proto/sametra.ts';
import { quiet, refreshNode, tick } from './state.js';

// posts, profiles, ratings, capabilities, requests, results, request status,
// files; not presence heartbeats, which arrive all the time
const KINDS = [11, 0, 31985, 31990, 5910, 6910, 7000, 1063];
const REQ = 2;
const SUB_EVENT = 4;

/** Whether the views are being refreshed by the live subscription. */
export let connected = false;

export function startLive() {
  if (typeof WebSocket === 'undefined') return () => {};
  let ws = null;
  let backoff = 1000;
  let timer = 0;
  let retry = 0;
  let stopped = false;

  const refresh = () => {
    timer = 0;
    if (quiet()) {
      // you're typing: try again shortly rather than move things under you
      timer = setTimeout(refresh, 1500);
      return;
    }
    tick.value++;
    refreshNode();
  };
  // a burst of events (say, a thread syncing in) refreshes once
  const changed = () => { if (!timer) timer = setTimeout(refresh, 500); };

  const open = () => {
    if (stopped) return;
    try {
      ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/');
    } catch {
      return later();
    }
    ws.binaryType = 'arraybuffer';
    ws.onopen = () => {
      backoff = 1000;
      connected = true;
      const since = Math.floor(Date.now() / 1000);
      ws.send(P.Frame.encode(P.Frame.fromPartial({ type: REQ, sub_id: 'live', filters: [{ kinds: KINDS, since }] })).finish());
    };
    ws.onmessage = (m) => {
      try {
        if (P.Frame.decode(new Uint8Array(m.data)).type === SUB_EVENT) changed();
      } catch { /* not a frame we know: ignore */ }
    };
    ws.onclose = () => { connected = false; later(); };
  };
  const later = () => {
    if (stopped) return;
    clearTimeout(retry);
    retry = setTimeout(open, backoff);
    backoff = Math.min(backoff * 2, 30000);
  };

  open();
  return () => { stopped = true; clearTimeout(retry); clearTimeout(timer); ws?.close(); };
}
