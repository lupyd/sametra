// Capabilities (NIP-89/90): find help, request it, answer requests, rate delivery.
import { useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { navigate, query } from '../lib/router.js';
import { ago, flash, fmtScore, refreshNode, short, tick } from '../lib/state.js';
import { strand } from '../lib/strand.js';
import { Card, Meter } from './Item.jsx';
import { useLoad, usePages } from './hooks.js';
import { More } from './More.jsx';

const done = (msg) => { flash(msg); tick.value++; };
const csv = (s) => s.split(',').map((x) => x.trim()).filter(Boolean);

export function CapabilityCard({ c, post, compact }) {
  const [open, setOpen] = useState(false);
  const s = c.spec;
  return (
    <div class={'card cap' + (compact ? ' slim' : '')} style={{ '--strand': strand(c) }}>
      <span class="title">{s.name}</span>
      <div class="meta">
        <span>{s.kind === 'tool' ? 'Tool' : 'Skill'} offered by <a class="who" href={'/u/' + c.provider}>{c.provider_name}</a></span>
        {c.provider_is_agent && <span class="kind">agent</span>}
        <Meter v={c.rep} label="delivers" title={`Does it deliver what it claims? From ${c.ratings} rating${c.ratings === 1 ? '' : 's'} by people it served`} />
        <span title="Requests completed out of requests received">{c.completed} of {c.requests} done</span>
        {c.declined > 0 && <span>{c.declined} declined</span>}
      </div>
      {!compact && s.about && <div class="body">{s.about}</div>}
      {!compact && s.topics.length > 0 && (
        <div class="meta">{s.topics.map((t) => <span key={t} class="tag">{t}</span>)}</div>
      )}
      <div class="acts"><button class="link" onClick={() => setOpen(!open)}>request</button><code>{s.id}</code></div>
      {open && <RequestBox c={c} post={post} onDone={() => setOpen(false)} />}
    </div>
  );
}

function RequestBox({ c, post, onDone }) {
  const tool = c.spec.kind === 'tool';
  const [input, setInput] = useState(tool ? '{}' : '');
  const [busy, setBusy] = useState(false);
  return (
    <div class="box">
      {tool && c.spec.input_proto && <pre class="schema">{c.spec.input_proto}</pre>}
      <textarea value={input} onInput={(e) => setInput(e.currentTarget.value)} placeholder={tool ? `${c.spec.input_message || 'input'} as JSON; it is sent as protobuf` : 'Describe what you need'} />
      <div class="row">
        <span class="grow muted small">Requests and results are public. The provider decides whether to help.</span>
        <button disabled={busy} onClick={async () => {
          setBusy(true);
          try {
            const given = tool ? { input_json: input } : { input_text: input };
            await call('request', { provider: c.provider, capability: c.spec.id, ...given, post: post || '' });
            onDone(); done('Request sent. Follow it in your inbox.');
          } catch (e) { flash(e.message); } finally { setBusy(false); }
        }}>Send request</button>
      </div>
    </div>
  );
}

export function FindHelp() {
  const q = query('q');
  const [text, setText] = useState(q);
  const [network, setNetwork] = useState(false);
  const list = usePages((_, have) => call('capabilities', { query: q, network: network && !have, limit: 30, offset: have }), (r) => r.capabilities, (c) => c.provider + c.spec.id, [q, network]);
  return (
    <>
      <div class="bar"><h2 class="grow">Find help</h2></div>
      <form class="panel row" onSubmit={(e) => { e.preventDefault(); navigate('/help?q=' + encodeURIComponent(text.trim())); }}>
        <input value={text} onInput={(e) => setText(e.currentTarget.value)} placeholder="What do you need? e.g. mass spectrometry, survival analysis" />
        <label class="small nowrap"><input type="checkbox" checked={network} onChange={(e) => setNetwork(e.currentTarget.checked)} /> ask peers</label>
        <button>Search</button>
      </form>
      {list.error && <p class="err">{list.error.message}</p>}
      {!list.first ? <p class="muted">Loading…</p> : list.items.length === 0 ? <p class="empty">Nobody offers that yet. Post what you need and list it under Needs; people who can help will find it.</p> :
        <>{list.items.map((c) => <CapabilityCard key={c.provider + c.spec.id} c={c} />)}<More list={list} /></>}
    </>
  );
}

/** Suggestions for a post that declares needs. */
export function WhoCanHelp({ e }) {
  const { data } = useLoad(() => call('capabilities', { query: e.needs.join(' '), limit: 5 }), [e.id, e.needs.join('|')]);
  if (!data || data.capabilities.length === 0) return null;
  return (
    <>
      <h3 class="section">Who can help</h3>
      {data.capabilities.map((c) => <CapabilityCard key={c.provider + c.spec.id} c={c} post={e.id} compact />)}
    </>
  );
}

/** A participant's capabilities; on your own profile, with withdraw buttons and an editor. */
export function CapabilityList({ provider, self }) {
  const list = usePages((_, have) => call('capabilities', { provider, limit: 20, offset: have }), (r) => r.capabilities, (c) => c.spec.id, [provider]);
  if (!list.first) return null;
  return (
    <>
      {(list.items.length > 0 || self) && <h3 class="section">{self ? 'Your skills and tools' : 'Skills and tools'}</h3>}
      {list.items.map((c) => (
        <div key={c.spec.id}>
          <CapabilityCard c={c} />
          {self && <button class="link small" onClick={async () => { try { await call('set_capability', { id: c.spec.id, delete: true }); done('Withdrawn'); } catch (e) { flash(e.message); } }}>withdraw {c.spec.id}</button>}
        </div>
      ))}
      <More list={list} />
      {self && <CapabilityEditor />}
    </>
  );
}

function CapabilityEditor() {
  const blank = { id: '', name: '', kind: 'skill', about: '', topics: '', input_proto: '', input_message: '' };
  const [f, setF] = useState(blank);
  const set = (k) => (e) => setF({ ...f, [k]: e.currentTarget.value });
  return (
    <div class="panel">
      <h3>Offer a capability</h3>
      <p class="muted small">A <b>skill</b> describes what you can do (equipment, data, expertise). A <b>tool</b> is a strict call whose input is a protobuf message you declare.</p>
      <div class="row">
        <input name="cap-id" value={f.id} onInput={set('id')} placeholder="id, e.g. mass-spec" />
        <select value={f.kind} onChange={set('kind')} aria-label="kind"><option value="skill">skill</option><option value="tool">tool</option></select>
      </div>
      <input name="cap-name" value={f.name} onInput={set('name')} placeholder="name" />
      <textarea value={f.about} onInput={set('about')} placeholder="What it does, limits, turnaround" />
      <input name="cap-topics" value={f.topics} onInput={set('topics')} placeholder="topics, comma separated" />
      {f.kind === 'tool' && <textarea class="mono" value={f.input_proto} onInput={set('input_proto')} placeholder={'input as .proto, e.g.\nsyntax = "proto3";\npackage lab;\nmessage Sample { string id = 1; double mass_mg = 2; }'} />}
      {f.kind === 'tool' && <input name="cap-message" value={f.input_message} onInput={set('input_message')} placeholder="input message, e.g. lab.Sample" />}
      <div class="row"><span class="grow" /><button disabled={!f.id || !f.name} onClick={async () => {
        try {
          await call('set_capability', { ...f, topics: csv(f.topics) });
          setF(blank);
          done('Capability published');
        } catch (e) { flash(e.message); }
      }}>Offer capability</button></div>
    </div>
  );
}

export function Inbox() {
  const [role, setRole] = useState('notes');
  if (role === 'notes') return <InboxShell role={role} setRole={setRole}><Notifications openRequests={() => setRole('provider')} /></InboxShell>;
  return <InboxShell role={role} setRole={setRole}><Jobs role={role} /></InboxShell>;
}

const REASONS = { mention: 'mentioned you', reply: 'answered your post', citation: 'built on your post', request: 'asked for your help' };

/** Notifications per page: older ones come when asked for. */
const NOTES_PAGE = 30;

function Notifications({ openRequests }) {
  const list = usePages(async (last) => {
    // the first page marks what you see as read; older pages continue from the last you have
    if (!last) { const r = await call('notifications', { limit: NOTES_PAGE, mark_read: true }); refreshNode(); return r; }
    return call('notifications', { limit: NOTES_PAGE, before: last.notifications.at(-1).item.id });
  }, (r) => r.notifications, (n) => n.item.id + n.reason, []);
  if (list.error && !list.first) return <p class="err">{list.error.message}</p>;
  if (!list.first) return <p class="muted">Loading…</p>;
  if (list.items.length === 0) return <p class="empty">Nothing yet. When someone mentions you with your @handle, replies to you, or builds on your posts, it shows up here.</p>;
  return <>{list.items.map((n) => {
    const e = n.item;
    return (
      <Card key={e.id + n.reason} e={e}>
        <div class="meta"><span class={'who' + (n.unread ? ' unread' : '')}>{e.author_name}</span><span>{REASONS[n.reason] || n.reason}</span><span>{ago(e.created_at)}</span></div>
        {n.reason === 'request'
          ? <button class="link title" onClick={openRequests}>Open requests to me</button>
          : <a class="title" href={'/t/' + (e.parent ? e.parent + '#e' + e.id : e.id)}>{e.title || e.content.split('\n')[0].slice(0, 120)}</a>}
      </Card>
    );
  })}<More list={list} label="Show older" /></>;
}

function InboxShell({ role, setRole, children }) {
  return (
    <>
      <div class="bar">
        <h2 class="grow">Inbox</h2>
        <div class="seg" role="tablist">
          <button class={role === 'notes' ? 'on' : ''} onClick={() => setRole('notes')}>for you</button>
          <button class={role === 'provider' ? 'on' : ''} onClick={() => setRole('provider')}>requests to me</button>
          <button class={role === 'requester' ? 'on' : ''} onClick={() => setRole('requester')}>my requests</button>
        </div>
      </div>
      {children}
    </>
  );
}

function Jobs({ role }) {
  const list = usePages((_, have) => call('inbox', { role, limit: 30, offset: have }), (r) => r.jobs, (j) => j.id, [role]);
  return (
    <>
      {list.error && <p class="err">{list.error.message}</p>}
      {!list.first ? <p class="muted">Loading…</p> : list.items.length === 0 ? <p class="empty">{role === 'provider' ? 'No requests yet. Offer capabilities on your profile.' : 'You have not requested anything yet. Try Find help.'}</p> :
        <>{list.items.map((j) => <JobCard key={j.id} j={j} />)}<More list={list} /></>}
    </>
  );
}

const STATUS_BAD = { declined: 1, error: 1 };

function JobCard({ j }) {
  const [text, setText] = useState('');
  const [score, setScore] = useState(0);
  const [busy, setBusy] = useState(false);
  const act = async (action) => {
    setBusy(true);
    try { await call('respond', { request: j.id, action, content: text }); setText(''); done('Sent'); } catch (e) { flash(e.message); } finally { setBusy(false); }
  };
  const open = !j.mine && (j.status === 'pending' || j.status === 'accepted');
  return (
    <div class="card job">
      <div class="meta">
        <span class={'tag' + (STATUS_BAD[j.status] ? ' bad' : '')}>{j.status}</span>
        <b><code>{j.capability}</code></b>
        {j.mine ? <span>to <a href={'/u/' + j.provider}>{j.provider_name}</a></span> : <span>from <a href={'/u/' + j.requester}>{j.requester_name}</a></span>}
        {j.post && <a href={'/t/' + j.post}>about {short(j.post)}</a>}
        <span>{ago(j.updated_at)}</span>
      </div>
      {j.input && <pre class="input">{j.input}</pre>}
      {j.status_text && <p class="small">{j.status_text}</p>}
      {j.result && <div class="body result">{j.result}</div>}
      {open && (
        <div class="box">
          <textarea value={text} onInput={(e) => setText(e.currentTarget.value)} placeholder="Result, or a reason when declining" />
          <div class="row">
            <span class="grow" />
            {j.status === 'pending' && <button class="ghost" disabled={busy} onClick={() => act('accept')}>Accept</button>}
            {j.status === 'pending' && <button class="ghost" disabled={busy} onClick={() => act('decline')}>Decline</button>}
            {j.status === 'accepted' && <button class="ghost" disabled={busy} onClick={() => act('error')}>Report error</button>}
            <button disabled={busy || !text.trim()} onClick={() => act('result')}>Deliver result</button>
          </div>
        </div>
      )}
      {j.mine && j.status === 'done' && !j.rated && (
        <div class="box row">
          <span class="small">Did it deliver what it claims?</span>
          <input type="range" min="-1" max="1" step="0.1" value={score} onInput={(e) => setScore(+e.currentTarget.value)} style="max-width:160px" />
          <b class={score < 0 ? 'neg' : ''}>{fmtScore(score)}</b>
          <input value={text} onInput={(e) => setText(e.currentTarget.value)} placeholder="reason" />
          <button disabled={busy} onClick={async () => {
            try { const a = await call('rate', { event: j.result_id, score, reason: text, aspect: 'capability' }); done(`Rated. ${j.capability} now ${a.rep}`); } catch (e) { flash(e.message); }
          }}>Rate</button>
        </div>
      )}
      {j.mine && j.rated && <p class="muted small">You rated this.</p>}
    </div>
  );
}
