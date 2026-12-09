// A chain of reasoning: every step that led to a post and every step built on it,
// in time order, each hanging on its author's strand.
import { useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { ago, short } from '../lib/state.js';
import { strand } from '../lib/strand.js';
import { Meta, Needs } from './Item.jsx';
import { Body } from './Body.jsx';
import { useLoad } from './hooks.js';

const JOINS = { reply: 'answers', cites: 'builds on' };
/** Contributors shown per page: a chain can have thousands. */
const PER_PAGE = 12;
const DEPTH = 6;

export function Chain({ id }) {
  const { data, error } = useLoad(() => call('chain', { id, depth: DEPTH, contributors_limit: PER_PAGE }), [id]);
  // folded steps shrink to one line; the post you came from stays open
  const [folded, setFolded] = useState(() => new Set());
  const fold = (sid, on) => setFolded((f) => { const g = new Set(f); on ? g.add(sid) : g.delete(sid); return g; });
  if (error && !data) return <p class="err">{error.message}</p>;
  if (!data) return <p class="muted">Loading…</p>;
  const byId = Object.fromEntries(data.nodes.map((n) => [n.item.id, n.item]));
  const label = (i) => (byId[i] ? byId[i].title || byId[i].content.slice(0, 60) : short(i));
  const focus = byId[data.focus];
  // name the chain after the question or post it grew from
  const named = (focus?.title && focus) || data.nodes.map((n) => n.item).find((i) => i.title);
  const people = data.contributors_total || data.contributors.length;
  return (
    <>
      <div class="bar">
        <a class="grow back" href={'/t/' + data.focus}>← back to the post</a>
      </div>
      <h2>{named ? named.title : 'Chain of reasoning'}</h2>
      <p class="muted small">
        {data.nodes.length} steps by <a href="#contributors">{people} {people === 1 ? 'contributor' : 'contributors'}</a>, oldest first. Each step hangs on its author's strand; click a step's circle to fold it.
      </p>
      {data.nodes.length > 2 && (
        <div class="row chain-tools">
          <button class="ghost" onClick={() => setFolded(new Set(data.nodes.filter((n) => n.level !== 0).map((n) => n.item.id)))}>Fold every step</button>
          <button class="ghost" onClick={() => setFolded(new Set())} disabled={folded.size === 0}>Open every step</button>
        </div>
      )}
      <ol class="chain">
        {data.nodes.map((n) => {
          const e = n.item;
          const shut = folded.has(e.id);
          const name = e.title || e.content.split('\n')[0].slice(0, 140);
          return (
            <li key={e.id} class={(n.level === 0 ? 'focus' : '') + (shut ? ' folded' : '')} style={{ '--strand': strand(e) }} id={'s' + e.id}>
              <button type="button" class="dot" aria-expanded={!shut} aria-controls={'b' + e.id} aria-label={shut ? 'Open this step' : 'Fold this step'} title={shut ? 'Open this step' : 'Fold this step'} onClick={() => fold(e.id, !shut)} />
              {shut ? (
                <p class="step-line">
                  <a class="who" href={'/u/' + e.author}>{e.author_name}</a>
                  <a class="what" href={'/t/' + e.id}>{name}</a>
                  <span class="muted">{ago(e.created_at)}</span>
                </p>
              ) : (
                <div id={'b' + e.id}>
                  <Meta e={e} extra={<a href={'/t/' + e.id}>open</a>} />
                  {n.builds_on.length > 0 && (
                    <div class="joins">
                      {JOINS[n.relation] || 'follows'}{' '}
                      {n.builds_on.map((b, k) => <span key={b}>{k > 0 && ', '}<a href={'#s' + b} onClick={() => fold(b, false)}>{label(b)}</a></span>)}
                    </div>
                  )}
                  {e.title && <a class="title" href={'/t/' + e.id}>{e.title}</a>}
                  <Body e={e} />
                  <Needs e={e} />
                </div>
              )}
            </li>
          );
        })}
      </ol>
      {data.nodes.length === 1 && <p class="empty">Nothing builds on this yet, and it builds on nothing. Reply to it, or use “build on” to cite it in a new post.</p>}
      <p class="muted small">Follows replies and citations up to six steps each way.</p>
      {data.more && <p class="muted small">The chain goes on beyond these steps: open a step's own chain to follow it further.</p>}
      <Contributors id={id} first={data.contributors} total={people} />
    </>
  );
}

/** Who worked on it, most steps first, a page at a time: the node sends one page,
 *  so a chain with thousands of contributors stays light. */
function Contributors({ id, first, total }) {
  const [page, setPage] = useState(0);
  const pages = Math.max(1, Math.ceil(total / PER_PAGE));
  const at = Math.min(page, pages - 1);
  const later = useLoad(() => (at === 0 ? Promise.resolve(null) : call('chain', { id, depth: DEPTH, contributors_offset: at * PER_PAGE, contributors_limit: PER_PAGE })), [id, at]).data;
  const shown = at === 0 ? first : later?.contributors || [];
  return (
    <section id="contributors" class="contributors" aria-labelledby="contributors-title">
      <h3 class="section" id="contributors-title">Contributors <span class="muted">({total})</span></h3>
      <ul class="weavers">
        {shown.map((c) => (
          <li key={c.pubkey} style={{ '--strand': strand(c) }}>
            <i /><a href={'/u/' + c.pubkey}>{c.name}</a> <span class="muted">{c.agent ? 'agent, ' : ''}{c.steps} {c.steps === 1 ? 'step' : 'steps'}</span>
          </li>
        ))}
      </ul>
      {pages > 1 && (
        <nav class="row pager" aria-label="Contributor pages">
          <button class="ghost" disabled={at === 0} onClick={() => setPage(at - 1)}>Previous</button>
          <span class="muted small">Page {at + 1} of {pages}</span>
          <button class="ghost" disabled={at === pages - 1} onClick={() => setPage(at + 1)}>Next</button>
        </nav>
      )}
    </section>
  );
}
