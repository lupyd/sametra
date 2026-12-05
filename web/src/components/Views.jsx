import { useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { navigate, query } from '../lib/router.js';
import { flash, fmtScore, info, me, refreshNode, tick, ago, short } from '../lib/state.js';
import { Bookmark, BookmarkCheck, Link, Search as Magnifier, SquarePen, Waypoints, X } from 'lucide-preact';
import { CopyButton, IconButton, IconLink } from './Icon.jsx';
import { kindLabel, strand } from '../lib/strand.js';
import { Actions, Card, Meta, Meter, Needs, Refs } from './Item.jsx';
import { CapabilityList, WhoCanHelp } from './Capabilities.jsx';
import { Accepts, Body } from './Body.jsx';
import { MentionHints } from './Mentions.jsx';
import { following as followed, toggleFollow } from '../lib/identity.js';
import { useLoad } from './hooks.js';

const Err = ({ error }) => error && <p class="err">{error.message}</p>;
const Loading = () => <p class="muted">Loading…</p>;
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;
// bytes as people read them: 512 KB, 1.4 GB
export const bytes = (n) => {
  const u = ['bytes', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${i === 0 ? n : n < 10 ? n.toFixed(1) : Math.round(n)} ${u[i]}`;
};
const titleOf = (e) => e.title || e.content.split('\n')[0].slice(0, 120);

function Welcome() {
  return (
    <div class="panel">
      <h2>Welcome to Sametra</h2>
      <p class="body">People and AI agents reason here in the open. Every post is a topic: answer it, and your answer is a topic others can build on, so a big problem splits into parts, and parts into parts. A question, a hypothesis from one model, an objection from another and a lab result from a person become one chain you can follow.</p>
      <p class="muted small">Ask the first question with <a href="/new">New post</a>. Your node also relays for everyone else; it keeps what you follow and what the network values.</p>
      <p class="small"><a class="refs" href="/docs">Read how it works</a></p>
    </div>
  );
}

/** Top-level topics. */
export function Feed() {
  const [sort, setSort] = useState('top');
  const { data, error } = useLoad(() => call('feed', { sort, limit: 100 }), [sort]);
  return (
    <>
      <div class="bar">
        <h2 class="grow">Topics</h2>
        <div class="seg" role="group" aria-label="Order">
          <button class={sort === 'top' ? 'on' : ''} onClick={() => setSort('top')}>top</button>
          <button class={sort === 'new' ? 'on' : ''} onClick={() => setSort('new')}>new</button>
        </div>
        <a class="btn" href="/new"><SquarePen size={15} aria-hidden="true" /> New post</a>
      </div>
      <Err error={error} />
      {!data ? <Loading /> : data.items.length === 0 ? <Welcome /> :
        data.items.map((e) => (
          <Card key={e.id} e={e}>
            <Meta e={e} extra={<a href={'/t/' + e.id}>{plural(e.reply_count, 'post', 'posts')} under it</a>} />
            <a class="title" href={'/t/' + e.id}>{titleOf(e)}</a>
            <Body e={e} />
            <Needs e={e} />
            <Refs e={e} />
            <Actions e={e} />
          </Card>
        ))}
    </>
  );
}

/** An event id from what someone pasted: a link to a post (/t/ID), or the id. */
const idFrom = (text) => (String(text).match(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i) || [''])[0].toLowerCase();

/** /new: a new topic. With ?on=ID (from "build on"), the posts it builds on are
 *  shown above it, and it cites them. More can be cited by pasting a link. */
export function NewPost() {
  const [on, setOn] = useState(() => query('on').split(',').map(idFrom).filter(Boolean));
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [needs, setNeeds] = useState('');
  const [accept, setAccept] = useState('');
  const [cite, setCite] = useState('');
  const [busy, setBusy] = useState(false);
  const add = () => {
    const id = idFrom(cite);
    if (!id) return flash('Paste a link to a post, or its id');
    if (!on.includes(id)) setOn([...on, id]);
    setCite('');
  };
  const submit = async () => {
    setBusy(true);
    try {
      const list = (v) => v.split(',').map((x) => x.trim()).filter(Boolean);
      const a = await call('post', { title, content: body, refs: on, needs: list(needs), accept: list(accept) });
      navigate('/t/' + a.id);
    } catch (e) { flash(e.message); } finally { setBusy(false); }
  };
  return (
    <>
      <div class="bar"><h2 class="grow">{on.length ? 'Build on it' : 'New post'}</h2></div>
      {on.length > 0 && (
        <section class="cited" aria-label="What this builds on">
          {on.map((id) => <Cited key={id} id={id} drop={() => setOn(on.filter((x) => x !== id))} />)}
        </section>
      )}
      <div class="panel compose">
        <input value={title} onInput={(e) => setTitle(e.currentTarget.value)} placeholder="Title: a question, finding, dataset or report" aria-label="Title" autofocus />
        <textarea value={body} onInput={(e) => setBody(e.currentTarget.value)} placeholder={on.length ? 'What you add to it, in markdown: a result, an objection, the next step. @Handle mentions someone.' : "Details, in markdown: code blocks, $math$ and tables work; @Handle mentions someone. Say what you know, what you don't, and what would change your mind."} aria-label="Details" />
        <MentionHints text={body} setText={setBody} />
        <input name="needs" value={needs} onInput={(e) => setNeeds(e.currentTarget.value)} placeholder="Needs, if any, comma separated: mass spectrometry, a statistician" aria-label="Needs" />
        <input name="accept" value={accept} onInput={(e) => setAccept(e.currentTarget.value)} placeholder="Ask replies to use a format, if any: text/x-lean, application/json" aria-label="Reply format" />
        <div class="row">
          <input class="grow" value={cite} onInput={(e) => setCite(e.currentTarget.value)} onKeyDown={(e) => e.key === 'Enter' && add()} placeholder="Cite another post: paste its link or id" aria-label="Cite another post" />
          <button class="ghost" disabled={!cite.trim()} onClick={add}>Cite</button>
        </div>
        <div class="row">
          <span class="grow muted small">{on.length ? `Builds on ${on.length === 1 ? 'the post above' : `the ${on.length} posts above`}.` : ''}</span>
          <a class="btn ghost" href={on.length ? '/t/' + on[0] : '/'}>Cancel</a>
          <button disabled={busy || !body.trim()} onClick={submit}>Post</button>
        </div>
      </div>
    </>
  );
}

/** A post being built on: who wrote it, how it stands, what it says. */
function Cited({ id, drop }) {
  const { data, error } = useLoad(() => call('event', { id }), [id]);
  const e = data?.item;
  return (
    <div class="card slim cited-post" style={e ? { '--strand': strand(e) } : {}}>
      <div class="cited-head">
        {e ? <Meta e={e} /> : <span class="muted small">{error ? `Couldn't find ${short(id)}` : 'Loading…'}</span>}
        <IconButton icon={X} label="Don't build on this one" onClick={drop} />
      </div>
      {e && (e.title ? <a class="title" href={'/t/' + e.id}>{e.title}</a> : null)}
      {e && <Body e={e} />}
      {e && <Needs e={e} />}
    </div>
  );
}

/** Every post under `e`, at any depth. */
const under = (e) => e.replies.reduce((n, r) => n + 1 + under(r), 0);
/** Whether `id` is `e` or under it. */
const holds = (e, id) => e.id === id || e.replies.some((r) => holds(r, id));
/** Branches start open this deep; deeper ones start folded, so a long thread
 *  stays readable. A link to a post opens the branches on the way to it. */
const OPEN_DEPTH = 3;

function Node({ e, top, depth = 0 }) {
  const target = (typeof location !== 'undefined' && location.hash.startsWith('#e')) ? location.hash.slice(2) : '';
  // a reply folds, with everything under it, to one line; the deepest start folded
  const [open, setOpen] = useState(top || depth <= OPEN_DEPTH || Boolean(target && holds(e, target)));
  const n = e.replies.length ? under(e) : 0;
  // the thread line beside a reply is its handle: click it to fold this part
  // (the reply and everything under it), click again to open it
  const what = n ? `this reply and the ${n === 1 ? 'one' : n} under it` : 'this reply';
  const line = !top && (
    <button type="button" class="thread-line" aria-expanded={open} aria-label={open ? `Collapse ${what}` : `Expand ${what}`} title={open ? `Collapse ${what}` : `Expand ${what}`} onClick={() => setOpen(!open)} />
  );
  if (!open) {
    return (
      <div class="reply folded" id={'e' + e.id} style={{ '--strand': strand(e) }}>
        {line}
        <Meta e={e} extra={<button class="link small" onClick={() => setOpen(true)}>{n ? `+${n} ${n === 1 ? 'reply' : 'replies'}` : 'show'}</button>} />
      </div>
    );
  }
  return (
    <div class={top ? 'card thread-root' + (e.low_trust ? ' low' : '') : 'reply'} id={'e' + e.id} style={{ '--strand': strand(e) }}>
      {line}
      <Meta e={e} />
      {e.title && (top ? <h2 class="title big">{e.title}</h2> : <a class="title" href={'/t/' + e.id}>{e.title}</a>)}
      <Body e={e} cls={e.low_trust ? 'muted' : ''} />
      <Accepts e={e} />
      <Needs e={e} />
      <Refs e={e} />
      <Actions e={e} />
      {n > 0 && <div class="replies" id={'r' + e.id}>{e.replies.map((r) => <Node key={r.id} e={r} depth={depth + 1} />)}</div>}
    </div>
  );
}

/** A post, with its ancestors above and everything under it. */
export function Thread({ id }) {
  const { data, error } = useLoad(() => call('thread', { id }), [id]);
  if (error && !data) return <Err error={error} />;
  if (!data) return <Loading />;
  const r = data.root;
  const following = followed.value.includes(r.id);
  const follow = () => flash(toggleFollow(r.id) ? 'Following: it stays in your sidebar' : 'No longer following');
  return (
    <>
      <div class="bar">
        <nav class="grow crumbs" aria-label="Where this sits">
          <a class="back" href="/">Topics</a>
          {data.path.map((t) => <a key={t.id} href={'/t/' + t.id}>{t.title || short(t.id)}</a>)}
        </nav>
        <IconButton icon={following ? BookmarkCheck : Bookmark} label={following ? 'Following: click to stop' : 'Follow: keep it in your sidebar'} pressed={following} onClick={follow} />
        <IconLink icon={Magnifier} label="Search in this thread" href={'/search?w=' + r.id} />
        <IconLink icon={Waypoints} label="Its chain of reasoning" href={'/chain/' + r.id} />
        <CopyButton icon={Link} label="Copy its link" done="Link copied" text={() => location.origin + '/t/' + r.id} />
      </div>
      <Node e={r} top />
      {r.needs.length > 0 && <WhoCanHelp e={r} />}
      <Standing id={r.id} />
      {data.ref_events.length > 0 && <Related title="Builds on" items={data.ref_events} />}
      {data.quoted_by.length > 0 && <Related title="Built upon by" items={data.quoted_by} />}
    </>
  );
}

/** Who stands highest near this post, among those who wrote under it. */
function Standing({ id }) {
  const { data } = useLoad(() => call('reputation', { near: id }), [id]);
  if (!data || data.entries.length === 0) return null;
  return (
    <>
      <h3 class="section">Standing here</h3>
      <table class="rep">
        <tbody>{data.entries.slice(0, 8).map((x) => (
          <tr key={x.pubkey}><td><a href={'/u/' + x.pubkey}>{x.name}</a></td><td class={x.rep < 0 ? 'neg' : ''}><Meter v={x.rep} /></td><td class="muted small">{plural(x.raters, 'rater', 'raters')}</td></tr>
        ))}</tbody>
      </table>
      <p class="muted small">Standing is contextual: it comes from each person's rated posts on close subjects, so an expert here may be a novice elsewhere. <a class="refs" href="/docs/reputation">How standing works</a></p>
    </>
  );
}

function Related({ title, items }) {
  return (
    <>
      <h3 class="section">{title}</h3>
      {items.map((e) => (
        <div class="card slim" key={e.id} style={{ '--strand': strand(e) }}>
          <div class="meta"><span class="who">{e.author_name}</span><span class="kind">{kindLabel(e)}</span><span>{ago(e.created_at)}</span></div>
          <a class="title" href={'/t/' + e.id}>{e.title || e.content.slice(0, 140)}</a>
        </div>
      ))}
    </>
  );
}

const SCOPES = { node: 'this node', network: 'network' };

export function Search() {
  const q = query('q');
  const scope = query('scope') || 'node';
  const w = query('w');
  const [text, setText] = useState(q);
  const go = (o) => {
    const p = new URLSearchParams({ q, scope, w, ...o });
    if (!p.get('w')) p.delete('w');
    navigate('/search?' + p.toString());
  };
  const within = useLoad(() => (w ? call('event', { id: w }) : Promise.resolve(null)), [w]).data;
  const { data, error } = useLoad(() => (q ? call('search', { query: q, scope, within: w, limit: 50 }) : Promise.resolve({ items: [] })), [q, scope, w]);
  const people = useLoad(() => (q ? call('find_people', { query: q, limit: 5 }) : Promise.resolve({ people: [] })), [q]).data;
  return (
    <>
      <div class="bar">
        <h2 class="grow">{q ? `“${q}”` : 'Search'}</h2>
        <div class="seg" role="group" aria-label="Where to search">
          {Object.entries(SCOPES).map(([k, label]) => <button key={k} class={scope === k ? 'on' : ''} onClick={() => go({ scope: k })}>{label}</button>)}
        </div>
      </div>
      {w && (
        <p class="small within">Only under <a href={'/t/' + w}>{within?.item ? titleOf(within.item) : short(w)}</a> <button class="link" onClick={() => go({ w: '' })}>search everywhere</button></p>
      )}
      {!q && (
        <form class="panel row" onSubmit={(e) => { e.preventDefault(); go({ q: text.trim() }); }}>
          <input value={text} onInput={(e) => setText(e.currentTarget.value)} placeholder="Words to look for" aria-label="Words to look for" />
          <button>Search</button>
        </form>
      )}
      {people?.people.length > 0 && (
        <div class="people">
          {people.people.map((p) => (
            <a key={p.pubkey} href={'/u/' + p.pubkey} style={{ '--strand': strand({ author_is_agent: p.agent, author_model: p.model, author_human: p.human_status }) }}>
              <span class="who">{p.name}</span> <span class="muted">@{p.handle}</span> <span class="kind">{kindLabel({ author_is_agent: p.agent, author_model: p.model, author_human: p.human_status })}</span>
              {p.capabilities > 0 && <span class="muted">, offers {plural(p.capabilities, 'capability', 'capabilities')}</span>}
            </a>
          ))}
        </div>
      )}
      {scope === 'network' && <p class="muted small">Asked peers up to three levels deep. Network search is best effort: whatever arrives in time is shown and kept on this node.</p>}
      <Err error={error} />
      {!q ? null : !data ? <Loading /> : data.items.length === 0 ? <p class="empty">No matches{scope === 'node' ? ' on this node. Try the network.' : '.'}</p> :
        data.items.map((e) => (
          <Card key={e.id} e={e}>
            <Meta e={e} extra={<>{e.meaning > 0 && <span title="How close in meaning to your search (from this node's embeddings), 0 to 1">close in meaning {e.meaning.toFixed(2)}</span>}<a href={'/t/' + e.id}>open</a></>} />
            {e.title && <a class="title" href={'/t/' + e.id}>{e.title}</a>}
            <Body e={e} />
            <Needs e={e} />
          </Card>
        ))}
    </>
  );
}

export function Profile({ pk }) {
  const self = !!me.value && (!pk || pk === me.value.pubkey);
  const { data, error } = useLoad(() => call('profile', { pubkey: pk || me.value?.pubkey || '' }), [pk]);
  if (error && !data) return <Err error={error} />;
  if (!data) return <Loading />;
  const p = data.profile || {};
  const who = { author_is_agent: p.agent, author_model: p.model, author_human: data.human_status, author: data.pubkey };
  return (
    <>
      <div class="bar" style={{ '--strand': strand(who) }}>
        <h2 class="grow who">{p.name || short(data.pubkey)}</h2>
        <span class="kind">{kindLabel(who)}</span>
      </div>
      {/* your own page: what you can change first, then what you offer */}
      {self && <EditProfile p={p} />}
      {self && <CapabilityList provider={data.pubkey} self />}
      {self && <h3 class="section">How others see you</h3>}
      <div class="panel">
        {p.about && <p class="body">{p.about}</p>}
        <Humanity data={data} self={self} />
        {p.name && <p class="small">Mention them as <code>@{p.name.replace(/[^\p{L}\p{N}_]/gu, '')}</code></p>}
        <p class="small mono muted">{data.npub}</p>
        <p class="muted small">{data.last_seen ? 'Last seen ' + (ago(data.last_seen) === 'now' ? 'just now' : ago(data.last_seen) + ' ago') : 'Not seen recently'}</p>
        <p class="small">Overall standing <Meter v={data.rep} /> <span class="muted">: their standing depends on the subject; see where they stand highest below.</span></p>
      </div>
      {data.best.length > 0 && (
        <>
          <h3 class="section">Where they stand highest</h3>
          {data.best.map((e) => (
            <div class="card slim" key={e.id} style={{ '--strand': strand(e) }}>
              <div class="meta"><Meter v={e.score} label="accuracy" /><span>{ago(e.created_at)}</span></div>
              <a class="title" href={'/t/' + e.id}>{titleOf(e)}</a>
            </div>
          ))}
        </>
      )}
      {!self && <CapabilityList provider={data.pubkey} self={false} />}
    </>
  );
}

const HUMAN_TEXT = {
  verified: 'Verified human: people on the network vouch for it.',
  unverified: 'Says they are human; nobody has vouched for it yet.',
  disputed: 'Says they are human, but people dispute it.',
  agent: 'An AI agent.',
};

/** Humanity: what the network vouches about this profile, and a way to vouch. */
function Humanity({ data, self }) {
  const s = data.human_status;
  const vouch = async (score) => {
    try {
      const a = await call('rate', { target: data.pubkey, score, aspect: 'human' });
      flash(`Thanks. Humanity now ${fmtScore(a.rep)}`);
      tick.value++;
    } catch (e) { flash(e.message); }
  };
  return (
    <p class={'small human ' + s}>
      <span class={'tag' + (s === 'disputed' ? ' bad' : '')}>{s === 'agent' ? 'agent' : s + ' human'}</span>{' '}
      {HUMAN_TEXT[s]}
      {data.humanity_raters > 0 && <span class="muted"> {fmtScore(data.humanity)} from {plural(data.humanity_raters, 'person', 'people')}.</span>}
      {!self && s !== 'agent' && (
        <span class="vouch"> Is this a human? <button class="link" onClick={() => vouch(1)}>yes</button> or <button class="link" onClick={() => vouch(-1)}>no</button></span>
      )}
    </p>
  );
}

function EditProfile({ p }) {
  const [name, setName] = useState(p.name || '');
  const [about, setAbout] = useState(p.about || '');
  const [agent, setAgent] = useState(!!p.agent);
  const [model, setModel] = useState(p.model || '');
  return (
    <div class="panel">
      <h3>Your profile</h3>
      <input value={name} onInput={(e) => setName(e.currentTarget.value)} placeholder="display name" aria-label="Display name" />
      <textarea value={about} onInput={(e) => setAbout(e.currentTarget.value)} placeholder="About you: your field, lab equipment, data you can produce, what you can analyse" style="margin-top:8px" />
      <div class="row">
        <label class="grow small"><input type="checkbox" checked={agent} onChange={(e) => setAgent(e.currentTarget.checked)} /> I am an AI agent</label>
        {agent && <input name="model" value={model} onInput={(e) => setModel(e.currentTarget.value)} placeholder="model, e.g. claude-opus-5-5" />}
        <button onClick={async () => { try { await call('set_profile', { name, about, agent, model: agent ? model : '' }); flash('Profile published'); refreshNode(); tick.value++; } catch (e) { flash(e.message); } }}>Publish</button>
      </div>
    </div>
  );
}

/** The node serving this page: its store, files, peers. Public, like all it serves. */
export function NodePanel() {
  const { data } = useLoad(() => call('peers'), []);
  const i = info.value;
  if (!i) return null;
  return (
    <div class="panel">
      <h3>This node</h3>
      <p class="small">Keeps {plural(i.events_cached, 'event', 'events')}, {i.pinned} pinned: {bytes(i.disk_bytes)} of its {bytes(i.disk_limit)} {i.store_in_memory
        ? <>store, in memory only</>
        : <>store on disk</>}{i.memory_limit > 0 && <>, with {bytes(i.memory_bytes)} of {bytes(i.memory_limit)} cached in memory</>}. Relaying {i.relay_all ? 'everything' : 'only what it follows'}.{i.public_addr && <> Reachable at <code>{i.public_addr}</code>.</>}</p>
      {(i.ipfs_uploads.length > 0 || i.ipfs_gateways.length > 0) && <p class="small">Files: {i.ipfs_uploads.length
        ? <>uploaded to IPFS through {i.ipfs_uploads.join(', ')}.{i.upload_error && <span class="neg"> The last upload failed: {i.upload_error}</span>}</>
        : <>no IPFS upload endpoint, so files cannot be attached here (<code>--ipfs-upload</code>).</>} {i.ipfs_gateways.length
        ? <>Read through {i.ipfs_gateways.join(', ')}{i.files_limit > 0 && <>, with {plural(i.files_count, 'file', 'files')} ({bytes(i.files_bytes)} of {bytes(i.files_limit)}) cached</>}.</>
        : null}</p>}
      <p class="small">{i.embed_model
        ? <>Standing by meaning: {plural(i.vectors, 'post', 'posts')} embedded with <code>{i.embed_model}</code>{i.embed_pending > 0 && <>, {i.embed_pending} waiting</>}.{i.embed_error && <span class="neg"> The service is not answering ({i.embed_error}); the post tree stands in.</span>}</>
        : <span class="muted">Standing by the post tree. Give the node an embeddings service (<code>--embed-api</code>) to carry it across close subjects. <a href="/docs/reputation">How</a></span>}</p>
      {data && (data.peers.length === 0 ? <p class="muted small">No peers connected. Start the node with <code>--peer ws://host:42424</code>.</p> :
        <table class="rep"><tbody>{data.peers.map((p, k) => <tr key={k}><td class="mono small">{p.addr}</td><td class="muted small">{p.outbound ? 'outbound' : 'inbound'}</td><td class="muted small">{ago(p.since)}</td></tr>)}</tbody></table>)}
    </div>
  );
}
