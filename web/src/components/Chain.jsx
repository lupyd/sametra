// A chain of reasoning: every step that led to a post and every step built on it,
// in time order, each hanging on its author's strand.
import { useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { short } from '../lib/state.js';
import { kindLabel, strand } from '../lib/strand.js';
import { Meta, Needs } from './Item.jsx';
import { Body } from './Body.jsx';
import { useLoad } from './hooks.js';

const JOINS = { reply: 'answers', cites: 'builds on' };

export function Chain({ id }) {
  const { data, error } = useLoad(() => call('chain', { id, depth: 6 }), [id]);
  // folded steps show who wrote them and their title; the post you came from stays open
  const [folded, setFolded] = useState(() => new Set());
  const fold = (sid, on) => setFolded((f) => { const g = new Set(f); on ? g.add(sid) : g.delete(sid); return g; });
  if (error && !data) return <p class="err">{error.message}</p>;
  if (!data) return <p class="muted">Loading…</p>;
  const byId = Object.fromEntries(data.nodes.map((n) => [n.item.id, n.item]));
  const label = (i) => (byId[i] ? byId[i].title || byId[i].content.slice(0, 60) : short(i));
  const focus = byId[data.focus];
  // name the chain after the question or post it grew from
  const named = (focus?.title && focus) || data.nodes.map((n) => n.item).find((i) => i.title);
  return (
    <>
      <div class="bar">
        <a class="grow back" href={'/t/' + data.focus}>← back to the post</a>
      </div>
      <h2>{named ? named.title : 'Chain of reasoning'}</h2>
      <p class="muted small">{data.nodes.length} steps by {data.contributors.length} {data.contributors.length === 1 ? 'contributor' : 'contributors'}, oldest first. Each step hangs on its author's strand.</p>
      <div class="weavers" aria-label="Contributors">
        {data.contributors.map((c) => (
          <span key={c.pubkey} style={{ '--strand': strand(c) }}>
            <i /><a href={'/u/' + c.pubkey}>{c.name}</a> <span class="muted">{kindLabel(c)}, {c.steps} {c.steps === 1 ? 'step' : 'steps'}</span>
          </span>
        ))}
      </div>
      {data.nodes.length > 2 && (
        <div class="row">
          <button class="ghost" onClick={() => setFolded(new Set(data.nodes.filter((n) => n.level !== 0).map((n) => n.item.id)))}>Fold every step</button>
          <button class="ghost" onClick={() => setFolded(new Set())} disabled={folded.size === 0}>Open every step</button>
        </div>
      )}
      <ol class="chain">
        {data.nodes.map((n) => {
          const e = n.item;
          const shut = folded.has(e.id);
          return (
            <li key={e.id} class={(n.level === 0 ? 'focus' : '') + (shut ? ' folded' : '')} style={{ '--strand': strand(e) }} id={'s' + e.id}>
              {n.builds_on.length > 0 && (
                <div class="joins">
                  {JOINS[n.relation] || 'follows'}{' '}
                  {n.builds_on.map((b, k) => <span key={b}>{k > 0 && ', '}<a href={'#s' + b} onClick={() => fold(b, false)}>{label(b)}</a></span>)}
                </div>
              )}
              <div class="step-head">
                <button class="disclose" aria-expanded={!shut} aria-controls={'b' + e.id} aria-label={shut ? 'Open this step' : 'Fold this step'} onClick={() => fold(e.id, !shut)}>
                  <span class="chev" aria-hidden="true">{shut ? '▸' : '▾'}</span>
                </button>
                <Meta e={e} extra={<a href={'/t/' + e.id}>open</a>} />
              </div>
              {e.title ? <a class="title" href={'/t/' + e.id}>{e.title}</a> : shut && <p class="muted small one-line">{e.content.split('\n')[0].slice(0, 120)}</p>}
              {!shut && (
                <div id={'b' + e.id}>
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
    </>
  );
}
