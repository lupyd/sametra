import { useEffect, useLayoutEffect, useState } from 'preact/hooks';
import { call, reachable, signInWanted } from '../lib/api.js';
import { following as followed } from '../lib/identity.js';
import { loc, match, navigate, setTitle } from '../lib/router.js';
import { info, me, refreshNode, retryAt, retryNow, short, tick, toast } from '../lib/state.js';
import { GuestNote, GuestPanel, SignIn } from './Account.jsx';
import { startLive } from '../lib/live.js';
import { FindHelp, Inbox } from './Capabilities.jsx';
import { Chain } from './Chain.jsx';
import { Mark, ThemeToggle } from './Mark.jsx';
import { Feed, NewPost, NodePanel, Profile, Search, Thread } from './Views.jsx';
import { useLoad } from './hooks.js';

const ROUTES = [
  ['/', Feed],
  ['/new', NewPost],
  ['/t/:id', Thread],
  ['/chain/:id', Chain],
  ['/u/:pk', Profile],
  ['/me', Me],
  ['/search', Search],
  ['/help', FindHelp],
  ['/inbox', Inbox],
  ['/account', ToMe],
  ['/node', NodePanel],
];

/** Your own profile; without an identity, how to get one. */
function Me() {
  return me.value ? <Profile /> : <GuestPanel />;
}

/** Old links to /account: your profile holds your identity now. */
function ToMe() {
  useEffect(() => navigate('/me', true), []);
  return null;
}

function route(path) {
  for (const [pat, C] of ROUTES) {
    const m = match(pat, path);
    if (m) return <C {...m} />;
  }
  return <p class="empty">There is nothing at this address. Go to the topics, or search.</p>;
}

const TITLES = { new: 'New post', search: 'Search', help: 'Find help', inbox: 'Inbox', node: 'This node', chain: 'Chain of reasoning' };

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

export default function App() {
  useEffect(() => { refreshNode(); }, []);
  // new posts appear as they arrive (not in tests: there is no node to subscribe to)
  useEffect(() => (import.meta.env.MODE === 'test' ? undefined : startLive()), []);
  const path = loc.value.split('?')[0];
  const [menu, setMenu] = useState(false);
  useEffect(() => setMenu(false), [path]);
  // named here by address; a topic or profile puts its own name when it loads
  useLayoutEffect(() => { if (!/^\/(t|u|me)\b/.test(path)) setTitle(TITLES[path.split('/')[1]]); }, [path]);
  const on = (p) => (path.startsWith(p) ? 'on' : '');
  return (
    <>
      <header>
        <button class="link burger" aria-label="Show topics you follow" onClick={() => setMenu(!menu)}>☰</button>
        <a class="brand" href="/"><Mark />Sametra</a>
        <form class="search" role="search" onSubmit={(e) => { e.preventDefault(); const q = e.currentTarget.q.value.trim(); q && navigate('/search?q=' + encodeURIComponent(q)); }}>
          <input name="q" placeholder="Search posts" aria-label="Search posts" />
        </form>
        <nav class="top">
          <a href="/help" class={on('/help')}>Find help</a>
          <a href="/inbox" class={on('/inbox')}>Inbox{me.value?.unread > 0 && <b class="count" aria-label={`${me.value.unread} unread`}>{me.value.unread}</b>}</a>
          <a href="/about">About</a>
          <a href="/docs">Docs</a>
        </nav>
        {me.value
          ? <a class="me" href="/me">{me.value.name || me.value.npub.slice(0, 14) + '…'}</a>
          : <button class="me ghost" onClick={() => (signInWanted.value = true)}>Sign in</button>}
        <ThemeToggle />
      </header>
      <Connection />
      <div class="wrap">
        <aside class={menu ? 'open' : ''}><Sidebar path={path} /></aside>
        <main>{route(path)}</main>
      </div>
      <GuestNote />
      {signInWanted.value && <SignIn />}
      {toast.value && <div class="toast" role="status" onClick={() => (toast.value = '')}>{toast.value}</div>}
    </>
  );
}

/** Seconds until `at` (ms), ticking while shown. */
function useCountdown(at) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!at) return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [at]);
  return at ? Math.max(0, Math.ceil((at - now) / 1000)) : 0;
}

// How long a node may be without peers before the app says so (it is normal for
// a moment after starting).
const ALONE_GRACE = 10;

/** Says when this page can't reach its node, or the node can't reach the network,
 *  and what is being done about it. */
function Connection() {
  const secs = useCountdown(retryAt.value);
  const i = info.value;
  if (!reachable.value) {
    return (
      <div class="banner down" role="alert">
        <p><b>Can't reach your node.</b> It may have stopped, or the connection to it dropped. What's on screen may be out of date, and nothing you post will be sent until it's back. {secs > 0 ? `Trying again in ${secs} s.` : 'Trying again now.'}</p>
        <button onClick={retryNow}>Try now</button>
      </div>
    );
  }
  if (i && i.peers === 0 && i.alone_since > 0 && Date.now() / 1e3 - i.alone_since > ALONE_GRACE) {
    return (
      <div class="banner alone" role="status">
        <p>
          <b>Not connected to other nodes.</b>{' '}
          {i.known_addrs > 0
            ? <>Your node keeps trying the {i.known_addrs === 1 ? 'address' : `${i.known_addrs} addresses`} it knows{i.retry_in > 0 ? `, next in ${i.retry_in} s` : ''}. You can still read and post: posts stay on your node and go out when it reconnects.</>
            : <>Your node has no other node to connect to. Start it with <code>--peer host:port</code>, or wait for another node to connect to it. Posts stay on your node until then.</>}
          {i.dial_error && <small class="why">Last attempt: {i.dial_error}</small>}
        </p>
        <a href="/docs/start#run-a-node">How to connect</a>
      </div>
    );
  }
  return null;
}

/** The topics, and the posts this node follows. */
function Sidebar({ path }) {
  const i = info.value;
  const following = followed.value;
  return (
    <>
      <nav>
        <a href="/" class={'c' + (path === '/' ? ' on' : '')}><span>All topics</span></a>
      </nav>
      <h3>Following</h3>
      <nav>
        {following.length === 0 && <p class="muted small">Follow a topic to keep it here, in your sidebar.</p>}
        {following.map((id) => <FollowedTopic key={id} id={id} on={path === '/t/' + id} />)}
      </nav>
      {i && <p class="stats"><a href="/node">Connected to {plural(i.peers, 'peer', 'peers')}. {plural(i.events_cached, 'event', 'events')} kept on this node.</a></p>}
    </>
  );
}

function FollowedTopic({ id, on }) {
  const { data } = useLoad(() => call('event', { id }), [id]);
  const it = data?.item;
  return (
    <a href={'/t/' + id} class={'c' + (on ? ' on' : '')} title={it?.content.slice(0, 200)}>
      <span>{it ? it.title || it.content.split('\n')[0].slice(0, 60) : short(id)}</span>
    </a>
  );
}

// keep `tick` imported so the sidebar refreshes with the views
void tick;
