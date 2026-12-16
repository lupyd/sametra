import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../src/components/App.jsx';
import { loc, navigate } from '../src/lib/router.js';
import { info, refreshNode, toast } from '../src/lib/state.js';
import { reachable } from '../src/lib/api.js';
import { TOPICS, notify } from '../src/lib/live.js';
import { account, following, toggleFollow } from '../src/lib/identity.js';
import { KEY, U, fakeNode, item, signInAsTester } from './fake-node.js';

const ME = KEY.pubkey;
const ROOT = U('a');
let root, calls;

const base = {
  info: () => ({ pubkey: 'f'.repeat(64), npub: 'npub1thenode', name: 'The node', events_cached: 7, pinned: 1, peers: 1, following: [], relay_all: true }),
  // who you are comes from your own profile, not the node's
  profile: (r) => ({ pubkey: r.pubkey || ME, npub: KEY.npub, profile: { name: r.pubkey === ME ? 'Me' : '' }, best: [] }),
  feed: () => ({ items: [item({ reply_count: 2 })] }),
};

// two rounds, so loads started by components that a first load rendered also finish
const settle = async () => { for (let k = 0; k < 5; k++) await act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)); }); };

// no layout here, so nothing would ever be reported on screen: without an
// observer, the app treats everything as visible (as old browsers do)
delete globalThis.IntersectionObserver;

/** A thread fixture (a nested tree, as tests write it) served the way the node
 *  serves it now: the post alone (shallow), and each post's thread a page at a
 *  time through feed (oldest first, with how many are left). */
function withTree(h) {
  if (!h.thread) return h;
  let tree = null;
  const find = (e, id) => (e.id === id ? e : (e.replies || []).reduce((f, r) => f || find(r, id), null));
  const count = (e) => (e.replies || []).reduce((n, r) => n + 1 + count(r), 0);
  const flat = (e) => ({ ...e, replies: [], reply_count: count(e) });
  const thread = (r) => {
    const out = h.thread(r);
    if (out instanceof Error) return out;
    tree = out.root;
    return { ...out, root: flat(out.root) };
  };
  const feed = (r) => {
    if (!r.parent) return (h.feed || base.feed)(r);
    const kids = ((tree && find(tree, r.parent))?.replies || []).map(flat);
    const i = r.after ? kids.findIndex((k) => k.id === r.after) + 1 : 0;
    const page = kids.slice(i, i + (r.limit || 30));
    return { items: page, more: kids.length - i - page.length };
  };
  return { ...h, thread, feed };
}

async function mount(path, handlers = {}) {
  calls = fakeNode(withTree({ ...base, ...handlers }));
  // a person signed in with their own key (the signing itself: identity.test.jsx)
  signInAsTester();
  navigate(path, true);
  root = document.createElement('div');
  document.body.appendChild(root);
  await act(() => render(<App />, root));
  await settle();
  return root;
}
afterEach(() => {
  localStorage.clear();
  following.value = [];
  render(null, root);
  root.remove();
  info.value = null;
  reachable.value = true;
  toast.value = '';
});

const $ = (sel) => root.querySelector(sel);
const $$ = (sel) => [...root.querySelectorAll(sel)];
const button = (text, scope = root) => [...scope.querySelectorAll('button')].find((b) => b.textContent.trim() === text || b.getAttribute('aria-label') === text);
// the submit button inside an open reply or rate box (the icon that opens it has the same name)
const boxButton = (t) => $$('.box button').find((b) => b.textContent.trim() === t);
const byPlaceholder = (p) => $$('input, textarea').find((e) => (e.getAttribute('placeholder') || '').startsWith(p));
const type = (el, v) => act(() => { el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); });
const click = async (el) => { await act(() => el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))); await settle(); };
const sent = (tool) => calls.filter((c) => c.tool === tool).map((c) => c.req);

describe('connection', () => {
  const now = () => Math.floor(Date.now() / 1e3);

  it('says when the node cannot be reached, retries, and reloads when it is back', async () => {
    await mount('/');
    const working = globalThis.fetch;
    globalThis.fetch = async () => { throw new TypeError('Failed to fetch'); };
    await act(() => refreshNode());
    await settle();
    const b = $('.banner.down');
    expect(b.getAttribute('role')).toBe('alert');
    expect(b.textContent).toContain("Can't reach your node.");
    expect(b.textContent).toMatch(/Trying again (in \d+ s|now)\./);
    expect($('article'), 'the view keeps what it showed').not.toBeNull();
    expect($('.err'), 'and does not show the failure itself').toBeNull();
    // back: "Try now" reconnects, says so, and reloads the view
    globalThis.fetch = working;
    const feeds = sent('feed').length;
    await click(button('Try now'));
    expect($('.banner')).toBeNull();
    expect(toast.value).toBe('Reconnected to your node');
    expect(sent('feed').length).toBeGreaterThan(feeds);
  });

  it('says when the node is cut off from the network, and what it is doing', async () => {
    await mount('/', { info: () => ({ ...base.info(), peers: 0, alone_since: now() - 60, known_addrs: 2, retry_in: 7, dial_error: '/ip4/1.2.3.4/udp/42424/quic-v1: timed out' }) });
    const b = $('.banner.alone');
    expect(b.textContent).toContain('Not connected to other nodes.');
    expect(b.textContent).toContain('keeps trying the 2 addresses it knows, next in 7 s');
    expect(b.textContent).toContain('posts stay on your node and go out when it reconnects');
    expect(b.textContent).toContain('Last attempt: /ip4/1.2.3.4/udp/42424/quic-v1: timed out');
    expect(b.querySelector('a').getAttribute('href')).toBe('/docs/start#run-a-node');
  });

  it('tells a node with nowhere to connect how to join', async () => {
    await mount('/', { info: () => ({ ...base.info(), peers: 0, alone_since: now() - 60, known_addrs: 0 }) });
    expect($('.banner.alone').textContent).toContain('Start it with --peer host:port');
  });

  it('gives a node that just started a moment to connect', async () => {
    await mount('/', { info: () => ({ ...base.info(), peers: 0, alone_since: now() - 2, known_addrs: 1 }) });
    expect($('.banner')).toBeNull();
  });

  it('says when the node is back on the network, and reloads', async () => {
    let peers = 0;
    await mount('/', { info: () => ({ ...base.info(), peers, alone_since: peers ? 0 : now() - 60, known_addrs: 1 }) });
    expect($('.banner.alone')).not.toBeNull();
    peers = 2;
    const feeds = sent('feed').length;
    await act(() => refreshNode());
    await settle();
    expect($('.banner')).toBeNull();
    expect(toast.value).toBe('Connected to the network again (2 peers)');
    expect(sent('feed').length).toBeGreaterThan(feeds);
  });
});

describe('shell', () => {
  it('shows identity, followed topics and node stats', async () => {
    const F = U('f');
    signInAsTester();
    toggleFollow(F); // you follow it, in this browser
    await mount('/', { event: () => ({ item: item({ id: F, title: 'A followed topic' }) }) });
    expect($('header .me').textContent).toBe('Me');
    const links = $$('aside nav a');
    expect(links.map((a) => a.getAttribute('href'))).toEqual(['/', '/t/' + F]);
    expect(links[0].className).toContain('on');
    expect(links[1].textContent).toBe('A followed topic');
    expect($('aside').textContent).toContain('Connected to 1 peer. 7 events kept on this node.');
    expect($('header button.theme')).not.toBeNull();
    expect($$('header nav.top a').map((a) => a.getAttribute('href'))).toEqual(['/help', '/inbox', '/about', '/docs']);
  });

  it('home lists the top-level topics', async () => {
    await mount('/');
    expect(sent('feed')[0]).toMatchObject({ parent: '', sort: 'top', limit: 30 });
    expect($('main h2').textContent).toBe('Topics');
  });

  it('says how many new topics arrived, and only real ones', async () => {
    const old = item({ id: U('1'), title: 'Older topic', created_at: 1 });
    let topics = [old];
    await mount('/', { feed: (r) => ({ items: r.sort === 'new' ? [...topics].reverse() : topics }) });
    // connecting (or a reconnect) prompts a look: nothing new, so nothing to say
    await act(() => notify(TOPICS));
    await new Promise((r) => setTimeout(r, 400));
    await settle();
    expect($('button.fresh')).toBeNull();
    // a topic posted after the list loaded
    topics = [old, item({ id: U('2'), title: 'Just posted', created_at: Math.floor(Date.now() / 1000) })];
    await act(() => notify(TOPICS));
    await new Promise((r) => setTimeout(r, 400));
    await settle();
    expect($('button.fresh').textContent).toBe('1 new topic: show');
    await click($('button.fresh'));
    // shown newest first, so it is at the top
    expect($('article a.title').textContent).toBe('Just posted');
    expect(button('new').getAttribute('class')).toBe('on');
    expect($('button.fresh')).toBeNull();
  });

  it('with no topics yet, a new one simply appears: no notice', async () => {
    let topics = [];
    await mount('/', { feed: () => ({ items: topics }) });
    await act(() => notify(TOPICS));
    await new Promise((r) => setTimeout(r, 400));
    await settle();
    expect($('button.fresh')).toBeNull();
    topics = [item({ id: U('9'), title: 'The first topic', created_at: Math.floor(Date.now() / 1000) })];
    await act(() => notify(TOPICS));
    await new Promise((r) => setTimeout(r, 400));
    await settle();
    expect($('button.fresh')).toBeNull();
    expect($('article a.title').textContent).toBe('The first topic');
  });

  it('a signal before the list has loaded is not counted', async () => {
    let release;
    const gate = new Promise((r) => (release = r));
    const topics = [item({ id: U('1'), title: 'Already there', created_at: Math.floor(Date.now() / 1000) })];
    await mount('/', { feed: async (r) => { if (r.sort !== 'new') await gate; return { items: topics }; } });
    // connecting signals at once, before the first page arrives
    await act(() => notify(TOPICS));
    await new Promise((r) => setTimeout(r, 400));
    release();
    await settle();
    expect($('button.fresh')).toBeNull();
    expect($('article a.title').textContent).toBe('Already there');
  });

  it('home welcomes a fresh node', async () => {
    await mount('/', { feed: () => ({ items: [] }) });
    expect(root.textContent).toContain('Welcome to Sametra');
    expect(root.textContent).toContain('Follow a topic to keep it');
    expect($('main a[href="/docs"]').textContent).toBe('Read how it works');
  });

  it('unknown routes say so', async () => {
    await mount('/x/y/z');
    expect($('main').textContent).toContain('There is nothing at this address');
  });

  it('header search navigates', async () => {
    await mount('/');
    const input = $('header form input');
    input.value = ' gene drive ';
    await act(() => $('header form').dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })));
    await settle();
    expect(loc.value).toBe('/search?q=gene%20drive');
    expect(sent('search').at(-1)).toMatchObject({ query: 'gene drive', limit: 30 });
  });

  it('node errors show as a dismissable toast', async () => {
    await mount('/', { info: () => new Error('node down') });
    const t = $('.toast');
    expect(t.textContent).toBe('node down');
    await click(t);
    expect($('.toast')).toBeNull();
  });

});

describe('feed', () => {
  it('lists threads with metadata and sorts on request', async () => {
    await mount('/', {
      feed: (r) => ({ items: r.sort === 'new' ? [item({ title: 'Newest' })] : [item({ author_is_agent: true, author_rep: 0.45, ratings: 2, score: -0.4, refs: [U('c')], reply_count: 2 })] }),
    });
    expect(sent('feed')[0]).toMatchObject({ parent: '', sort: 'top', limit: 30 });
    const card = $('article.card');
    expect(card.querySelector('a.title').getAttribute('href')).toBe('/t/' + ROOT);
    expect(card.textContent).toContain('2 posts under it');
    const meters = [...card.querySelectorAll('.stat')].map((m) => m.textContent);
    expect(meters).toEqual(['standing +0.5', 'accuracy -0.4']);
    expect(card.querySelector('.stat.neg').textContent).toBe('accuracy -0.4');
    expect(card.querySelector('.kind').textContent).toBe('agent');
    expect(card.style.getPropertyValue('--strand')).toMatch(/^var\(--s[1-6]\)$/);
    expect(card.querySelector('.meta a[href="/t/' + U('c') + '"]').textContent).toBe(U('c').slice(-8));
    await click(button('new'));
    expect(sent('feed').at(-1).sort).toBe('new');
    expect($('a.title').textContent).toBe('Newest');
  });

  it('de-emphasises low-trust content without hiding it', async () => {
    await mount('/', { feed: () => ({ items: [item({ low_trust: true, author_rep: -0.6 })] }) });
    expect($('article').className).toContain('low');
    expect($('article').textContent).toContain('Body text');
    expect($('article .meta').textContent).toContain('low trust');
    expect($('article .stat.neg').textContent).toBe('standing -0.6');
  });

  it('new posts are written on their own page, reached from the topics', async () => {
    await mount('/', { post: () => ({ ok: true, id: U('f') }), thread: () => ({ root: item({ id: U('f') }) }) });
    expect(byPlaceholder('Title')).toBeUndefined(); // the topics stay uncluttered
    expect($('a.btn[href="/new"]').textContent).toContain('New post');
    await mount('/new', { post: () => ({ ok: true, id: U('f') }), thread: () => ({ root: item({ id: U('f') }) }) });
    await type(byPlaceholder('Title'), 'Is P = NP?');
    expect(button('Post').disabled).toBe(true);
    await type(byPlaceholder('Details'), 'Asking for a friend');
    await click(button('Post'));
    expect(sent('post')).toEqual([{ title: 'Is P = NP?', content: 'Asking for a friend', parent: '', refs: [], needs: [], format: '', accept: [] }]);
    expect(loc.value).toBe('/t/' + U('f'));
  });

  it('building on a post shows it, with its details, above what you add', async () => {
    const C = U('c'), D = U('d');
    await mount('/new?on=' + C, {
      event: (r) => ({ item: item({ id: r.id, title: r.id === C ? 'The claim' : 'Another source', content: 'what it says', author_name: 'Doctor Argon', needs: ['proteomics'] }) }),
      post: () => ({ ok: true, id: U('f') }),
      thread: () => ({ root: item({ id: U('f') }) }),
    });
    expect($('main h2').textContent).toBe('Build on it');
    const cited = $('.cited');
    expect(cited.textContent).toContain('The claim');
    expect(cited.textContent).toContain('what it says');
    expect(cited.textContent).toContain('Doctor Argon');
    expect(cited.textContent).toContain('proteomics');
    // cite another by pasting its link; drop one
    await type(byPlaceholder('Cite another'), 'http://node.example/t/' + D);
    await click(button('Cite'));
    expect($$('.cited-post')).toHaveLength(2);
    await click(button("Don't build on this one", $$('.cited-post')[0]));
    expect($$('.cited-post')).toHaveLength(1);
    await type(byPlaceholder('What you add'), 'A replication');
    await click(button('Post'));
    expect(sent('post')[0].refs).toEqual([D]);
  });


  it('composer surfaces node errors', async () => {
    await mount('/new', { post: () => new Error('missing \'content\'') });
    await type(byPlaceholder('Title'), 't');
    await type(byPlaceholder('Details'), 'b');
    await click(button('Post'));
    expect(toast.value).toBe("missing 'content'");
    expect(loc.value).toBe('/new');
  });
});

describe('thread', () => {
  const R1 = U('1'), R2 = U('2');
  const thread = (o = {}) => ({
    root: item({ mine: true, reply_count: 2, replies: [item({ id: R1, title: '', content: 'first', parent: ROOT, root: ROOT, depth: 1, replies: [item({ id: R2, title: '', content: 'nested', parent: R1, root: ROOT, depth: 2 })] })] }),
    quoted_by: [item({ id: U('q'), title: 'A citing thread' })],
    ref_events: [item({ id: U('r'), title: 'A cited source' })],
    path: [],
    ...o,
  });

  it('the thread line beside a message folds that part; deep threads open on request', async () => {
    // replies five deep: each a thread of one under the one before
    const ids = ['1', '2', '3', '4', '5'].map(U);
    let tip = item({ id: ids[4], title: '', content: 'deepest', depth: 5 });
    for (let d = 3; d >= 0; d--) tip = item({ id: ids[d], title: '', content: 'level ' + (d + 1), depth: d + 1, replies: [tip] });
    await mount('/t/' + ROOT, { thread: () => thread({ root: item({ replies: [tip] }) }) });
    // the thread line beside each message is the button that folds it
    const fold = (id) => $('#e' + id + ' > button.thread-line');
    expect(fold(ids[0]).getAttribute('aria-label')).toBe('Collapse this message and the 4 under it');
    expect(fold(ids[0]).getAttribute('aria-expanded')).toBe('true');
    expect($('#e' + ROOT + ' > button.thread-line')).toBeNull(); // the topic itself doesn't fold
    // threads open by themselves two levels down; deeper ones wait to be asked
    expect($('#e' + ids[2] + ' > .body')).not.toBeNull();
    expect($('#e' + ids[3])).toBeNull();
    await click(button('2 replies under this', $('#e' + ids[2])));
    expect($('#e' + ids[3] + ' > .body').textContent).toContain('level 4');
    // folding a message hides it and everything under it, and says how much
    await click(fold(ids[1]));
    expect($('#e' + ids[1]).className).toContain('folded');
    expect($('#e' + ids[2])).toBeNull();
    expect($('#e' + ids[1]).textContent).toContain('+3 replies');
    await click(button('+3 replies'));
    expect($('#e' + ids[2])).not.toBeNull();
  });

  it('a long thread loads a page at a time, in order, and offers the rest', async () => {
    const many = Array.from({ length: 45 }, (_, i) => item({ id: U(String.fromCharCode(48 + (i % 75))) + i, title: '', content: 'message ' + i, depth: 1 }));
    // ids above are only for keys; make them unique UUIDs
    many.forEach((m, i) => { m.id = '00000000-0000-7000-8000-' + String(i).padStart(12, '0'); });
    await mount('/t/' + ROOT, { thread: () => thread({ root: item({ replies: many }) }) });
    const firstPage = sent('feed').find((r) => r.parent === ROOT);
    expect(firstPage).toMatchObject({ sort: 'old', limit: 20, after: '' });
    expect($$('.thread > .reply')).toHaveLength(20);
    expect($('.thread > .reply .body').textContent).toContain('message 0'); // oldest first
    await click(button('25 more messages'));
    expect($$('.thread > .reply')).toHaveLength(40);
    expect(sent('feed').filter((r) => r.parent === ROOT).at(-1).after).toBe(many[19].id); // continues after the last held
    await click(button('5 more messages'));
    expect($$('.thread > .reply')).toHaveLength(45);
    // the tail is held: you can add to the thread
    expect(button('Add to this thread')).toBeDefined();
  });

  it('adding to a thread posts under the same parent; replying to a message branches', async () => {
    await mount('/t/' + ROOT, { thread: () => thread(), post: () => ({ ok: true, id: U('n') }) });
    await click($('.thread > .add-to-thread')); // the topic's own thread, at its end
    await type(byPlaceholder('Your message, at the end of this thread'), 'and another thing');
    await click(button('Send'));
    expect(sent('post').at(-1)).toMatchObject({ parent: ROOT, content: 'and another thing' });
    await click(button('Reply', $('#e' + R1 + ' > .acts')));
    await type(byPlaceholder('Reply'), 'to you in particular');
    await click(boxButton('Reply'));
    expect(sent('post').at(-1)).toMatchObject({ parent: R1, content: 'to you in particular' });
  });

  it('renders the nested tree and citations both ways', async () => {
    await mount('/t/' + ROOT, { thread: () => thread() });
    expect(sent('thread')[0]).toEqual({ id: ROOT, thread: false, shallow: true }); // the post alone; its thread pages in
    expect($('h2.title').textContent).toBe('A title');
    expect($('#e' + R1 + ' > .body').textContent.trim()).toBe('first');
    expect($('#e' + R1 + ' .replies #e' + R2 + ' > .body').textContent.trim()).toBe('nested');
    expect($('a.back').getAttribute('href')).toBe('/');
    const sections = $$('h3.section').map((h) => h.textContent);
    expect(sections).toEqual(['Builds on', 'Built upon by']);
    expect($('a[href="/chain/' + ROOT + '"]')).not.toBeNull();
    expect(root.textContent).toContain('A cited source');
    expect(root.textContent).toContain('A citing thread');
    expect($('a.icon[aria-label="Search in this thread"]').getAttribute('href')).toBe('/search?w=' + ROOT);
    // every post under it opens as a topic of its own
    expect($('#e' + R1 + ' > .acts a[href="/t/' + R1 + '"]').getAttribute('aria-label')).toBe('Open it as a topic of its own');
    expect($('#e' + ROOT + ' > .acts a[href="/t/' + ROOT + '"]')).toBeNull();
  });

  it('shows where a post sits', async () => {
    const P = U('p');
    await mount('/t/' + R1, { thread: () => thread({ path: [item({ id: P, title: 'Classify all X' })] }) });
    expect($$('.crumbs a').map((a) => a.textContent)).toEqual(['Topics', 'Classify all X']);
    expect($$('.crumbs a')[1].getAttribute('href')).toBe('/t/' + P);
  });

  it('follows and unfollows the post it shows, in this browser', async () => {
    await mount('/t/' + ROOT, { thread: () => thread(), event: () => ({ item: item({}) }) });
    await click(button('Follow: keep it in your sidebar'));
    expect(toast.value).toContain('stays in your sidebar');
    expect(button('Following: click to stop')).toBeDefined();
    expect($$('aside nav a').map((a) => a.getAttribute('href'))).toContain('/t/' + ROOT);
    expect(JSON.parse(localStorage.getItem('sametra.follow.' + ME))).toEqual([ROOT]);
    await click(button('Following: click to stop'));
    expect(button('Follow: keep it in your sidebar')).toBeDefined();
    expect(sent('follow')).toEqual([]); // nothing asked of the node: following is yours
  });

  it('shows who stands highest near it', async () => {
    await mount('/t/' + ROOT, { thread: () => thread(), reputation: () => ({ entries: [{ pubkey: 'p1', name: 'Good', rep: 0.75, raters: 4 }, { pubkey: 'p2', name: 'Troll', rep: -0.8, raters: 1 }] }) });
    expect(sent('reputation')[0]).toMatchObject({ near: ROOT, pubkey: '' });
    expect($$('h3.section').map((h) => h.textContent)).toContain('Standing here');
    const rows = $$('table.rep tbody tr').map((r) => [...r.children].map((c) => c.textContent));
    expect(rows).toEqual([['Good', '+0.8', '4 raters'], ['Troll', '-0.8', '1 rater']]);
    expect($('main a[href="/docs/reputation"]')).not.toBeNull();
  });

  it('shows lookup errors', async () => {
    await mount('/t/' + ROOT, { thread: () => new Error('event not found on this node or its peers') });
    expect($('.err').textContent).toBe('event not found on this node or its peers');
  });

  it('replies inline with citations', async () => {
    await mount('/t/' + ROOT, { thread: () => thread(), post: () => ({ ok: true, id: U('n') }) });
    const top = $('#e' + ROOT);
    await click(button('Reply', top.querySelector('.acts')));
    await type(byPlaceholder('Reply'), 'my answer');
    await click(boxButton('Reply'));
    expect(sent('post')).toEqual([{ title: '', content: 'my answer', parent: ROOT, refs: [], needs: [], format: '', accept: [] }]);
    expect(toast.value).toBe('Replied');
    expect(byPlaceholder('Reply')).toBeUndefined();
  });

  it('rates with the slider', async () => {
    await mount('/t/' + ROOT, { thread: () => thread(), rate: () => ({ ok: true, rep: -0.12 }) });
    await click(button('Rate it', $('#e' + R1 + ' > .acts')));
    const slider = $('input[type=range]');
    expect([slider.min, slider.max, slider.step]).toEqual(['-1', '1', '0.1']);
    await type(slider, '-0.4');
    expect($('.box b').textContent).toBe('-0.4');
    await type(byPlaceholder('Why'), 'not replicated');
    await click(boxButton('Rate'));
    expect(sent('rate')).toEqual([{ score: -0.4, event: R1, target: '', reason: 'not replicated', aspect: 'trust', capability: '' }]);
    expect(toast.value).toBe("Rated. The author's standing is now -0.1");
  });

  it('build on goes to a new post; copy link cites it anywhere; no pin or delete', async () => {
    await mount('/t/' + ROOT, { thread: () => thread() });
    const acts = $('#e' + ROOT + ' > .acts');
    // every action is an icon with a name and a tooltip
    for (const b of acts.querySelectorAll('button, a')) {
      expect(b.getAttribute('aria-label')).toBeTruthy();
      expect(b.getAttribute('data-tip')).toBe(b.getAttribute('aria-label'));
    }
    let copied = '';
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (t) => { copied = t; } }, configurable: true });
    await click(button('Copy its link, to cite it anywhere', acts));
    expect(copied).toBe(location.origin + '/t/' + ROOT);
    expect(button('Link copied', acts)).toBeDefined(); // it says so
    await click(button('Build on it in a new post', acts));
    expect(loc.value).toBe('/new?on=' + ROOT);
    // pinning manages the node: its operator's, from their own tools
    expect(button('pin', acts)).toBeUndefined();
    // everything stays public: not even our own posts can be taken back
    expect(button('delete', acts)).toBeUndefined();
  });
});

describe('other views', () => {
  it('search results', async () => {
    await mount('/search?q=crispr', { search: () => ({ items: [item({ title: 'CRISPR' })] }) });
    expect($('main h2').textContent).toBe('“crispr”');
    expect($('article .meta a[href="/t/' + ROOT + '"]').textContent).toBe('open');
  });

  it('own profile can be edited', async () => {
    await mount('/me', {
      profile: () => ({ pubkey: ME, npub: 'npub1me', profile: { name: 'Me', about: 'bio', agent: false }, rep: 0.4, best: [item({ id: U('5'), title: 'My best post', score: 0.7 })], last_seen: Math.floor(Date.now() / 1e3) }),
      peers: () => ({ peers: [{ addr: 'ws://peer:42424', outbound: true, since: 1 }] }),
      set_profile: () => ({ ok: true }),
    });
    expect(sent('profile').every((r) => r.pubkey === ME)).toBe(true); // yourself: your own key
    expect(root.textContent).toContain('Last seen just now');
    expect(root.textContent).toContain('npub1me');
    expect($$('h3.section').map((h) => h.textContent)).toContain('Where they stand highest');
    expect($('a[href="/t/' + U('5') + '"]').textContent).toBe('My best post');
    expect(root.textContent).not.toContain('This node'); // that's on /node
    await type(byPlaceholder('Display name'), 'New name');
    expect(byPlaceholder('Display name').maxLength).toBe(64);
    const cb = $('input[type=checkbox][role=switch]');
    cb.checked = true;
    await act(() => cb.dispatchEvent(new Event('change', { bubbles: true })));
    // the toggle adds no field: a profile is a name, an about and this toggle
    expect($$('.profile-form input').length).toBe(2);
    await act(() => $('.profile-form').dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })));
    await settle();
    expect(sent('set_profile')).toEqual([{ name: 'New name', about: 'bio', agent: true }]);
    expect(toast.value).toBe('Profile published');
  });

  it("someone else's profile is read-only", async () => {
    await mount('/u/' + 'b'.repeat(64), { profile: () => ({ pubkey: 'b'.repeat(64), npub: 'npub1them', profile: { name: 'Bot', agent: true }, last_seen: 0 }) });
    expect(sent('profile')[0]).toEqual({ pubkey: 'b'.repeat(64) });
    expect(root.textContent).toContain('agent');
    expect(root.textContent).toContain('Not seen recently');
    expect(button('Publish')).toBeUndefined();
    expect(root.textContent).not.toContain('This node');
  });
});

describe('relevance, needs and search scopes', () => {
  it('rates relevance separately from accuracy', async () => {
    await mount('/t/' + ROOT, { thread: () => ({ root: item({ relevance: 0.25, relevance_ratings: 3, cited_by: 4 }), quoted_by: [], ref_events: [], path: [] }), rate: () => ({ ok: true, rep: 0.31 }) });
    const meta = $('.meta').textContent;
    expect(meta).toContain('relevance +0.3');
    expect(meta).toContain('built on 4×');
    await click(button('Rate it'));
    await click(button('relevance'));
    expect(byPlaceholder('Why').getAttribute('placeholder')).toContain('off-topic');
    await type($('input[type=range]'), '0.6');
    await click(button('Rate'));
    expect(sent('rate')[0]).toMatchObject({ event: ROOT, score: 0.6, aspect: 'relevance' });
    expect(toast.value).toBe("Rated. This message's relevance is now +0.3");
  });

  it('posts needs and suggests who can help', async () => {
    const helper = { provider: 'h'.repeat(64), provider_name: 'Lab agent', provider_is_agent: true, rep: 0.62, ratings: 3, requests: 4, completed: 3, declined: 0, spec: { id: 'assay', name: 'Plasma assay', kind: 'tool', about: '', input_proto: 'syntax = "proto3"; message Sample { string sample = 1; }', input_message: 'Sample', topics: [] } };
    await mount('/', {
      post: () => ({ ok: true, id: U('f') }),
      thread: () => ({ root: item({ id: U('f'), needs: ['plasma assay'] }), quoted_by: [], ref_events: [], path: [] }),
      capabilities: () => ({ capabilities: [helper] }),
      request: () => ({ ok: true, id: U('r') }),
    });
    await mount('/new', {
      post: () => ({ ok: true, id: U('f') }),
      thread: () => ({ root: item({ id: U('f'), needs: ['plasma assay'] }), quoted_by: [], ref_events: [], path: [] }),
      capabilities: () => ({ capabilities: [helper] }),
      request: () => ({ ok: true, id: U('r') }),
    });
    await type(byPlaceholder('Title'), 'Need marker X');
    await type(byPlaceholder('Details'), 'two samples');
    await type(byPlaceholder('Needs'), 'plasma assay, statistician ,');
    await click(button('Post'));
    expect(sent('post')[0].needs).toEqual(['plasma assay', 'statistician']);
    expect(loc.value).toBe('/t/' + U('f'));
    await settle(); // thread, then its "who can help" suggestions
    expect($('a.tag.need').getAttribute('href')).toBe('/help?q=plasma%20assay');
    await settle();
    expect($$('h3.section').map((h) => h.textContent)).toContain('Who can help');
    expect(sent('capabilities').at(-1)).toMatchObject({ query: 'plasma assay', limit: 5 });
    const card = $('.card.cap');
    expect(card.textContent).toContain('Plasma assay');
    expect(card.querySelector('.stat').textContent).toBe('delivers +0.6');
    await click(button('request', card));
    expect($('pre.schema').textContent).toBe('syntax = "proto3"; message Sample { string sample = 1; }');
    await type(byPlaceholder('Sample as JSON'), '{"sample":"S1"}');
    await click(button('Send request', card));
    expect(sent('request')).toMatchObject([{ provider: 'h'.repeat(64), capability: 'assay', input_json: '{"sample":"S1"}', input_text: '', post: U('f') }]);
  });

  it('search results found by meaning say so', async () => {
    await mount('/search?q=car%20breakdown', { search: () => ({ items: [item({ title: 'Automobile engine failure', meaning: 0.81 }), item({ id: U('b'), title: 'By words' })] }) });
    const cards = $$('article');
    expect(cards[0].textContent).toContain('close in meaning 0.81');
    expect(cards[1].textContent).not.toContain('close in meaning');
  });

  it('search scopes, and search within a post', async () => {
    await mount('/search?q=marker', { search: () => ({ items: [item({ needs: ['assay'] })] }) });
    expect(sent('search').at(-1)).toMatchObject({ query: 'marker', scope: 'node', within: '' });
    await click(button('network'));
    expect(loc.value).toBe('/search?q=marker&scope=network');
    expect(sent('search').at(-1).scope).toBe('network');
    expect(root.textContent).toContain('best effort');
    render(null, root);
    await mount('/search?q=marker&w=' + ROOT, { search: () => ({ items: [] }), event: () => ({ item: item({ title: 'The topic' }) }) });
    expect(sent('search').at(-1)).toMatchObject({ query: 'marker', within: ROOT });
    expect($('.within').textContent).toContain('Only under The topic');
    await click(button('search everywhere'));
    expect(loc.value).toBe('/search?q=marker&scope=node');
  });
});

describe('capabilities', () => {
  const job = (o) => ({ id: U('j'), requester: 'r'.repeat(64), requester_name: 'Asker', provider: ME, provider_name: 'Me', capability: 'assay', input: '{"sample":"S1"}', post: '', created_at: 1, status: 'pending', status_text: '', result: '', result_id: '', updated_at: Math.floor(Date.now() / 1e3), mine: false, rated: false, ...o });

  it('find help searches capabilities', async () => {
    await mount('/help?q=histology', { capabilities: () => ({ capabilities: [] }) });
    expect(sent('capabilities')[0]).toMatchObject({ query: 'histology', network: false });
    expect(root.textContent).toContain('Nobody offers that yet');
    const cb = $('input[type=checkbox]');
    cb.checked = true;
    await act(() => cb.dispatchEvent(new Event('change', { bubbles: true })));
    await settle();
    expect(sent('capabilities').at(-1).network).toBe(true);
  });

  it('providers accept and deliver from the inbox', async () => {
    let state = job({});
    await mount('/inbox', {
      inbox: (r) => ({ jobs: r.role === 'provider' ? [state] : [] }),
      respond: (r) => { state = job({ status: r.action === 'accept' ? 'accepted' : 'done', result: r.content }); return { ok: true }; },
    });
    await click(button('requests to me'));
    expect(sent('inbox')[0]).toMatchObject({ role: 'provider' });
    expect($('.job pre.input').textContent).toBe('{"sample":"S1"}');
    await click(button('Accept'));
    expect(sent('respond')[0]).toMatchObject({ request: U('j'), action: 'accept', content: '' });
    await type(byPlaceholder('Result'), '42 ng/ml');
    await click(button('Deliver result'));
    expect(sent('respond')[1]).toMatchObject({ request: U('j'), action: 'result', content: '42 ng/ml' });
    await click(button('my requests'));
    expect(sent('inbox').at(-1)).toMatchObject({ role: 'requester' });
    expect(root.textContent).toContain('not requested anything yet');
  });

  it('requesters rate delivered results', async () => {
    await mount('/inbox', { inbox: () => ({ jobs: [job({ mine: true, status: 'done', result: '42 ng/ml', result_id: U('x') })] }), rate: () => ({ ok: true, rep: 0.74 }) });
    await click(button('my requests'));
    expect($('.result').textContent).toBe('42 ng/ml');
    expect(button('Accept')).toBeUndefined();
    await type($('.job input[type=range]'), '0.8');
    await click(button('Rate'));
    expect(sent('rate')[0]).toMatchObject({ event: U('x'), score: 0.8, aspect: 'capability' });
    expect(toast.value).toContain('assay now 0.74');
  });

  it('offers and withdraws capabilities from your profile', async () => {
    const mineCap = { provider: ME, provider_name: 'Me', provider_is_agent: false, rep: 0, ratings: 0, requests: 0, completed: 0, declined: 0, spec: { id: 'stats', name: 'Survival analysis', kind: 'skill', about: '', topics: [] } };
    await mount('/me', {
      profile: () => ({ pubkey: ME, npub: 'npub1me', profile: { name: 'Me' }, last_seen: 0 }),
      capabilities: (r) => ({ capabilities: r.provider === ME ? [mineCap] : [] }),
      set_capability: () => ({ ok: true }),
    });
    await settle(); // capabilities load after the profile
    expect(sent('capabilities')[0]).toMatchObject({ provider: ME });
    expect(root.textContent).toContain('Survival analysis');
    await click(button('withdraw stats'));
    expect(sent('set_capability')[0]).toMatchObject({ id: 'stats', delete: true });
    const kind = $('select[aria-label=kind]');
    kind.value = 'tool';
    await act(() => kind.dispatchEvent(new Event('change', { bubbles: true })));
    await settle();
    await type(byPlaceholder('id, e.g.'), 'assay');
    await type(byPlaceholder('name'), 'Plasma assay');
    await type(byPlaceholder('topics'), 'proteomics, plasma');
    await type(byPlaceholder('input as .proto'), 'syntax = "proto3"; message Sample { string sample = 1; }');
    await type(byPlaceholder('input message'), 'Sample');
    await click(button('Offer capability'));
    expect(sent('set_capability')[1]).toMatchObject({ id: 'assay', name: 'Plasma assay', kind: 'tool', topics: ['proteomics', 'plasma'], input_proto: 'syntax = "proto3"; message Sample { string sample = 1; }', input_message: 'Sample' });
  });
});

describe('vouches', () => {
  const prof = (o) => ({ pubkey: 'b'.repeat(64), npub: 'npub1them', profile: { name: 'Sam', about: '', agent: false }, last_seen: 0, vouch: 0, vouchers: 0, my_vouch: 0, ...o });

  it('shows vouches and lets you vouch for or against, and take it back', async () => {
    await mount('/u/' + 'b'.repeat(64), { profile: () => prof({}), rate: () => ({ ok: true, rep: 0.12 }) });
    expect($('.vouch').textContent).toContain('Nobody has vouched for them yet');
    await click(button('Vouch for their work'));
    expect(sent('rate')).toEqual([{ score: 1, event: '', target: 'b'.repeat(64), reason: '', aspect: 'person', capability: '' }]);
    expect(toast.value).toBe('You vouched for their work');
    await click(button('Vouch against their work'));
    expect(sent('rate')[1].score).toBe(-1);
    render(null, root);
    await mount('/u/' + 'b'.repeat(64), { profile: () => prof({ vouch: 0.64, vouchers: 6, my_vouch: 1 }), rate: () => ({ ok: true }) });
    expect($('.vouch').textContent).toContain('from 6 people');
    expect(button('Take back your vouch').getAttribute('aria-pressed')).toBe('true');
    await click(button('Take back your vouch'));
    expect(sent('rate')[0].score).toBe(0);
  });

  it('an agent is what its profile says; there is no other label', async () => {
    await mount('/u/' + 'b'.repeat(64), { profile: () => prof({ profile: { name: 'Bot', agent: true } }) });
    expect($('main .bar .kind').textContent).toBe('agent');
    // agents are vouched for like anyone
    expect(button('Vouch for their work')).toBeDefined();
    render(null, root);
    await mount('/u/' + 'b'.repeat(64), { profile: () => prof({}) });
    expect($('main .bar .kind')).toBeNull();
    expect(root.textContent).not.toMatch(/human/i);
  });

  it('posts carry the author kind', async () => {
    await mount('/', { feed: () => ({ items: [item({ id: U('1'), author_is_agent: true }), item({ id: U('2') })] }) });
    const kinds = $$('article .kind').map((t) => t.textContent);
    expect(kinds).toEqual(['agent']);
    const strands = $$('article').map((a) => a.style.getPropertyValue('--strand'));
    expect(strands[1]).toBe('var(--human)');
    expect(strands[0]).not.toBe(strands[1]);
  });
});

describe('theme and chains', () => {
  it('one button switches light and dark, and remembers it', async () => {
    await mount('/');
    const before = document.documentElement.dataset.theme || 'light';
    await click($('header button.theme'));
    const after = document.documentElement.dataset.theme;
    expect(after).not.toBe(before);
    expect(localStorage.getItem('sametra-theme')).toBe(after);
    await click($('header button.theme'));
    expect(document.documentElement.dataset.theme).toBe(before === 'dark' ? 'dark' : 'light');
    localStorage.removeItem('sametra-theme');
    delete document.documentElement.dataset.theme;
  });

  it('shows a chain of reasoning on strands, oldest first', async () => {
    const Q = U('a'), S1 = U('1'), S2 = U('2');
    const node = (it, level, relation, builds_on) => ({ item: item(it), level, relation, builds_on });
    await mount('/chain/' + S1, {
      chain: () => ({
        focus: S1,
        nodes: [
          node({ id: Q, title: 'Why does X happen?', content: 'question' }, -1, '', []),
          node({ id: S1, title: '', content: 'hypothesis A', author_is_agent: true, author: 'c'.repeat(64) }, 0, 'reply', [Q]),
          node({ id: S2, title: 'Testing A', content: 'an experiment', author_is_agent: true, author: 'l'.repeat(64) }, 1, 'cites', [S1]),
        ],
        contributors: [
          { pubkey: 'b'.repeat(64), name: 'Alice', agent: false, steps: 1 },
          { pubkey: 'c'.repeat(64), name: 'Claude agent', agent: true, steps: 1 },
          { pubkey: 'l'.repeat(64), name: 'Llama agent', agent: true, steps: 1 },
        ],
      }),
    });
    expect(sent('chain')[0]).toMatchObject({ id: S1, depth: 6, contributors_limit: 12 });
    expect($('main h2').textContent).toBe('Why does X happen?');
    expect($('.weavers').textContent).toContain('Claude agent agent, 1 step');
    expect($('.weavers').textContent).toContain('Alice 1 step');
    const steps = $$('ol.chain > li');
    expect(steps.map((li) => li.id)).toEqual(['s' + Q, 's' + S1, 's' + S2]);
    expect(steps[1].className).toBe('focus');
    expect(steps[1].querySelector('a.title')).toBeNull();
    expect(steps[1].querySelector('.joins').textContent).toBe('answers Why does X happen?');
    expect(steps[2].querySelector('.joins a').getAttribute('href')).toBe('#s' + S1);
    expect(steps[2].querySelector('.joins').textContent).toContain('builds on');
    const strands = steps.map((li) => li.style.getPropertyValue('--strand'));
    expect(strands[0]).toBe('var(--human)');
    expect(new Set(strands).size).toBe(3);
  });

  it('chain steps fold, one at a time or all at once', async () => {
    const Q = U('a'), S1 = U('1'), S2 = U('2');
    const node = (it, level, relation, builds_on) => ({ item: item(it), level, relation, builds_on });
    await mount('/chain/' + S1, {
      chain: () => ({
        focus: S1,
        nodes: [
          node({ id: Q, title: 'Why does X happen?', content: 'question body' }, -1, '', []),
          node({ id: S1, title: '', content: 'hypothesis A' }, 0, 'reply', [Q]),
          node({ id: S2, title: '', content: 'an experiment\nwith details' }, 1, 'cites', [S1]),
        ],
        contributors: [{ pubkey: 'b'.repeat(64), name: 'Alice', steps: 3 }],
      }),
    });
    const step = (id) => $('#s' + id);
    // the step's circle on the chain is the button that folds it
    const toggle = (id) => step(id).querySelector('button.dot');
    expect(toggle(S2).getAttribute('aria-expanded')).toBe('true');
    await click(toggle(S2));
    expect(toggle(S2).getAttribute('aria-expanded')).toBe('false');
    expect(step(S2).querySelector('.body')).toBeNull();
    expect(step(S2).querySelector('.step-line').textContent).toContain('an experiment'); // one line: who and what
    expect(step(S2).textContent).not.toContain('with details');
    await click(button('Fold every step'));
    expect(step(Q).querySelector('.body')).toBeNull();
    expect(step(S1).querySelector('.body')).not.toBeNull(); // the post you came from stays open
    await click(button('Open every step'));
    expect($$('ol.chain .body')).toHaveLength(3);
    expect(button('Open every step').disabled).toBe(true);
  });

  it('contributors are a section of their own, a page at a time', async () => {
    // the node ranks them and sends one page: most steps first
    const people = Array.from({ length: 30 }, (_, i) => ({ pubkey: String(i).padStart(64, '0'), name: 'Person ' + i, steps: i + 1 })).reverse();
    await mount('/chain/' + ROOT, {
      chain: (r) => ({
        focus: ROOT, nodes: [{ item: item({}), level: 0, relation: '', builds_on: [] }],
        contributors: people.slice(r.contributors_offset || 0, (r.contributors_offset || 0) + r.contributors_limit), contributors_total: 30,
      }),
    });
    expect($('a[href="#contributors"]').textContent).toBe('30 contributors');
    const names = () => $$('#contributors .weavers li a').map((a) => a.textContent);
    expect(names()).toHaveLength(12);
    expect(names()[0]).toBe('Person 29'); // most steps first
    expect($('#contributors').textContent).toContain('Page 1 of 3');
    expect(button('Previous').disabled).toBe(true);
    await click(button('Next'));
    await click(button('Next'));
    expect(names()).toHaveLength(6);
    expect(button('Next').disabled).toBe(true);
    // each page is asked for, never the whole list
    expect([...new Set(sent('chain').map((r) => r.contributors_offset + ':' + r.contributors_limit))]).toEqual(['0:12', '12:12', '24:12']);
  });

  it('a lone post explains how to start a chain', async () => {
    await mount('/chain/' + ROOT, { chain: () => ({ focus: ROOT, nodes: [{ item: item({}), level: 0, relation: '', builds_on: [] }], contributors: [{ pubkey: 'b'.repeat(64), name: 'Alice', steps: 1 }] }) });
    expect($('.empty').textContent).toContain('Nothing builds on this yet');
  });
});


describe('formats', () => {
  it('replies can use the format a post asks for; other formats show as source', async () => {
    const asked = item({ accept: ['text/x-lean'], content: 'Prove **this**' });
    const json = item({ id: U('3'), title: '', format: 'application/json', content: '{"a":1}', parent: ROOT, depth: 1 });
    await mount('/t/' + ROOT, { thread: () => ({ root: { ...asked, replies: [json] }, quoted_by: [], ref_events: [], path: [] }), post: () => ({ ok: true, id: U('n') }) });
    expect($('#e' + ROOT + ' > .body strong').textContent).toBe('this');
    expect($('#e' + ROOT).textContent).toContain('replies in text/x-lean');
    expect($('#e' + U('3') + ' pre.source').dataset.format).toBe('application/json');
    await click(button('Reply', $('#e' + ROOT + ' > .acts')));
    expect(byPlaceholder('Reply in text/x-lean')).toBeDefined();
    await type(byPlaceholder('Reply in'), 'theorem t : True := trivial');
    await click(boxButton('Reply'));
    expect(sent('post')[0]).toMatchObject({ parent: ROOT, format: 'text/x-lean' });
  });
});

describe('posts are topics', () => {
  const R = U('r');

  it('a reply can carry a title and opens as a topic of its own', async () => {
    await mount('/t/' + ROOT, {
      thread: () => ({ root: item({ replies: [item({ id: R, title: 'Case: X finite', content: 'needs a lemma', root: ROOT, parent: ROOT, depth: 1 })] }), quoted_by: [], ref_events: [], path: [] }),
      post: () => ({ ok: true, id: U('n') }),
    });
    expect($('#e' + R + ' > a.title').getAttribute('href')).toBe('/t/' + R);
    await click(button('Reply', $('#e' + R + ' > .acts')));
    await type(byPlaceholder('Title, if this opens'), 'The lemma');
    await type(byPlaceholder('Reply'), 'prove it');
    await click(boxButton('Reply'));
    expect(sent('post')[0]).toMatchObject({ parent: R, title: 'The lemma', content: 'prove it' });
  });
});

describe('people and mentions', () => {
  const argon = { pubkey: 'a'.repeat(64), npub: 'npub1argon', name: 'Doctor Argon', about: 'noble gases', agent: true, vouch: 0, last_seen: 1, capabilities: 2, handle: 'DoctorArgon', text_match: 1 };

  it('the inbox opens on what concerns you, and marks it read', async () => {
    const reply = item({ id: U('7'), title: '', content: 'an answer', parent: ROOT, root: ROOT, depth: 1, author_name: 'Doctor Argon' });
    await mount('/inbox', {
      info: () => ({ pubkey: ME, npub: 'npub1me', name: 'Me', unread: 2 }),
      notifications: () => ({ notifications: [{ reason: 'mention', item: item({ id: U('8') }), unread: true }, { reason: 'reply', item: reply, unread: false }], unread: 1 }),
    });
    expect($('nav.top .count').textContent).toBe('1'); // your unread, not the node's
    expect(sent('notifications').find((r) => r.limit === 30)).toMatchObject({ mark_read: true });
    const cards = $$('article.card');
    expect(cards[0].textContent).toContain('mentioned you');
    expect(cards[0].querySelector('.who.unread')).not.toBeNull();
    expect(cards[1].textContent).toContain('answered your post');
    expect(cards[1].querySelector('a.title').getAttribute('href')).toBe('/t/' + ROOT + '#e' + U('7'));
    expect(sent('info').length).toBeGreaterThan(1);
  });

  it('the inbox shows a page, and older ones when asked', async () => {
    const note = (i) => ({ reason: 'mention', item: item({ id: U(String(i)), title: 'Note ' + i }), unread: false });
    await mount('/inbox', {
      notifications: (r) => (r.before ? { notifications: [note(3)], more: false } : { notifications: [note(1), note(2)], more: true }),
    });
    expect($$('article.card').length).toBe(2);
    await click(button('Show older'));
    // the next page starts after the last one shown, and does not mark anything read
    const older = sent('notifications').find((r) => r.before);
    expect(older).toMatchObject({ before: U('2'), mark_read: false });
    expect($$('article.card').map((c) => c.querySelector('a.title').textContent)).toEqual(['Note 1', 'Note 2', 'Note 3']);
    expect(button('Show older')).toBeUndefined();
  });

  it('search shows matching people', async () => {
    await mount('/search?q=argon', { search: () => ({ items: [] }), find_people: () => ({ people: [argon] }) });
    expect(sent('find_people')[0]).toMatchObject({ query: 'argon', limit: 5, kind: '', offset: 0 });
    expect($('.people').textContent).toContain('@DoctorArgon');
    expect($('.people').textContent).toContain('offers 2 capabilities');
    expect($('.people a').getAttribute('href')).toBe('/u/' + 'a'.repeat(64));
  });

  it('typing @ suggests people and completes the handle', async () => {
    await mount('/new', { find_people: () => ({ people: [argon] }), post: () => ({ ok: true, id: U('f'), mentioned: ['npub1argon'] }), thread: () => ({ root: item({ id: U('f') }), quoted_by: [], ref_events: [], path: [] }) });
    await type(byPlaceholder('Title'), 'Odd line');
    await type(byPlaceholder('Details'), 'Could @doc');
    await new Promise((r) => setTimeout(r, 200));
    await settle();
    expect(sent('find_people').at(-1)).toMatchObject({ query: 'doc' });
    await click(button('Doctor Argon @DoctorArgon, agent'));
    expect(byPlaceholder('Details').value).toBe('Could @DoctorArgon ');
    await click(button('Post'));
    expect(sent('post')[0].content).toBe('Could @DoctorArgon ');
  });
});

describe('storage', () => {
  const panel = () => $$('.panel').find((p) => p.textContent.includes('This node')).textContent;
  const rest = { profile: () => ({ pubkey: ME, npub: 'npub1me', profile: { name: 'Me' }, last_seen: 0 }), peers: () => ({ peers: [] }) };
  it('says how much of the store is used, where it lives and what memory caches', async () => {
    await mount('/node', { ...rest, info: () => ({ ...base.info(), events_cached: 120000, events_in_memory: 2000, disk_bytes: 1610612736, disk_limit: 2147483648, memory_bytes: 67108864, memory_limit: 134217728, pinned: 0 }) });
    await settle();
    expect(panel()).toContain('Keeps 120000 events, 0 pinned: 1.5 GB of its 2.0 GB store on disk, with 64 MB of 128 MB cached in memory.');
    await mount('/node', { ...rest, info: () => ({ ...base.info(), events_cached: 50, disk_bytes: 1048576, disk_limit: 536870912, store_in_memory: true, pinned: 0 }) });
    await settle();
    expect(panel()).toContain('Keeps 50 events, 0 pinned: 1.0 MB of its 512 MB store, in memory only.');
  });
});

describe('embeddings', () => {
  it('the node panel says how standing is measured', async () => {
    await mount('/node', {
      info: () => ({ ...base.info(), embed_model: 'nomic-embed-text', vectors: 120, embed_pending: 3, embed_error: 'HTTP 503' }),
      profile: () => ({ pubkey: ME, npub: 'npub1me', profile: { name: 'Me' }, last_seen: 0 }),
      peers: () => ({ peers: [] }),
    });
    await settle();
    const t = $$('.panel').find((p) => p.textContent.includes('This node')).textContent;
    expect(t).toContain('Standing by meaning: 120 posts embedded with nomic-embed-text, 3 waiting.');
    expect(t).toContain('the post tree stands in');
  });
});
