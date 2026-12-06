import { effect, signal } from '@preact/signals';
import { Offline, call, reachable } from './api.js';
import { account } from './identity.js';

export const info = signal(null);
/** Who is signed in: { pubkey, npub, name, unread }, or null (reading only). */
export const me = signal(null);
export const tick = signal(0); // bumps on background refresh
export const toast = signal('');

export async function refreshNode() {
  try {
    const prev = info.value;
    const i = await call('info');
    info.value = i;
    me.value = await whoAmI(i);
    // the static pages (about, docs) show the same name in the same bar
    try {
      if (me.value) localStorage.setItem('sametra.me', me.value.name || me.value.npub.slice(0, 14) + '…');
      else localStorage.removeItem('sametra.me');
    } catch { /* storage off: those pages show Sign in */ }
    // back on the network after being cut off: say so, and reload what is shown
    // (the node catches up from its peers as it reconnects)
    if (prev && prev.peers === 0 && i.peers > 0) {
      flash(`Connected to the network again (${i.peers} ${i.peers === 1 ? 'peer' : 'peers'})`);
      tick.value++;
    }
  } catch (e) {
    if (!(e instanceof Offline)) toast.value = e.message;
  }
}

async function whoAmI(i) {
  const a = account.value;
  if (a?.mode !== 'key') return null;
  const [p, n] = await Promise.all([
    call('profile', { pubkey: a.pubkey }).catch(() => null),
    call('notifications', { limit: 50 }).catch(() => null),
  ]);
  return { pubkey: a.pubkey, npub: a.npub, name: p?.profile?.name || '', unread: n?.unread || 0 };
}

// signing in or out changes what every view shows
let lastAccount = account.value;
effect(() => {
  const a = account.value;
  if (a === lastAccount) return;
  lastAccount = a;
  tick.value++;
  refreshNode();
});

// While the node can't be reached: try again after 1 s, doubling up to 15 s, and
// at once when the browser comes back online or the tab is shown again.
export const retryAt = signal(0);
let wait = 1000;
let timer = 0;
function retryLater() {
  clearTimeout(timer);
  retryAt.value = Date.now() + wait;
  timer = setTimeout(async () => {
    retryAt.value = 0;
    await refreshNode();
    if (!reachable.value) {
      wait = Math.min(wait * 2, 15000);
      retryLater();
    }
  }, wait);
}
export function retryNow() {
  clearTimeout(timer);
  retryAt.value = 0;
  refreshNode().then(() => !reachable.value && retryLater());
}
let down = false;
effect(() => {
  const up = reachable.value;
  if (!up && !down) {
    down = true;
    wait = 1000;
    retryLater();
  } else if (up && down) {
    down = false;
    clearTimeout(timer);
    retryAt.value = 0;
    flash('Reconnected to your node');
    tick.value++;
  }
});
addEventListener('online', () => !reachable.value && retryNow());
document.addEventListener('visibilitychange', () => !document.hidden && !reachable.value && retryNow());

export function flash(msg) {
  toast.value = msg;
  setTimeout(() => toast.value === msg && (toast.value = ''), 3500);
}

export const ago = (t) => {
  const d = Date.now() / 1e3 - t;
  return d < 60 ? 'now' : d < 3600 ? ((d / 60) | 0) + 'm' : d < 86400 ? ((d / 3600) | 0) + 'h' : ((d / 86400) | 0) + 'd';
};
/** A short label for an id or key: for an event id (a UUIDv7, whose start is its time)
 *  the last eight characters, for a pubkey the first eight. */
export const short = (x) => (x.length === 36 && x[8] === '-' ? x.slice(-8) : x.slice(0, 8));
/** -1..1 score for display: one decimal, explicit sign. */
export const fmtScore = (s) => (s > 0 ? '+' : '') + (Math.round(s * 10) / 10).toFixed(1);

/** Someone is typing or composing: don't move the page under them. */
export const quiet = () => !!document.querySelector('textarea:focus, input:focus, select:focus, .box, .veil');

// Refresh views in the background unless the user is typing.
setInterval(() => {
  if (document.hidden || !reachable.value || quiet()) return;
  tick.value++;
  refreshNode();
}, 6000);
