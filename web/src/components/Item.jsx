import { useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { navigate } from '../lib/router.js';
import { MentionHints } from './Mentions.jsx';
import { ago, flash, fmtScore, short, tick } from '../lib/state.js';
import { GitBranchPlus, Link, Reply, Scale, SquareArrowOutUpRight, Waypoints } from 'lucide-preact';
import { CopyButton, IconButton, IconLink } from './Icon.jsx';
import { kindLabel, strand } from '../lib/strand.js';

/** A -1..1 value as a short track centred on zero, with the number beside it. */
export function Meter({ v, label, title }) {
  const x = Math.max(-1, Math.min(1, v || 0));
  const fill = `left:${50 + Math.min(0, x) * 50}%;width:${Math.abs(x) * 50}%`;
  return (
    <span class={'meter' + (x < 0 ? ' neg' : '')} title={title}>
      {label}
      <i><b style={fill} /></i>
      {fmtScore(x)}
    </span>
  );
}

/** A score in a line of details: the word and the number, no bar. */
export function Stat({ v, label, title }) {
  const x = Math.max(-1, Math.min(1, v || 0));
  return <span class={'stat' + (x < 0 ? ' neg' : '')} title={title}>{label} <b>{fmtScore(x)}</b></span>;
}

export function Meta({ e, extra }) {
  return (
    <div class="meta" style={{ '--strand': strand(e) }}>
      <a class="who" href={'/u/' + e.author}>{e.author_name}</a>
      {kindLabel(e) && <span class="kind">{kindLabel(e)}</span>}
      {Math.abs(e.author_rep || 0) >= 0.05 && <Stat v={e.author_rep} label="standing" title="The author's standing near this post, from their rated posts on close subjects: −1 to 1" />}
      {e.ratings > 0 && <Stat v={e.score} label="accuracy" title={`Weighted accuracy from ${e.ratings} rating${e.ratings === 1 ? '' : 's'}`} />}
      {e.relevance_ratings > 0 && <Stat v={e.relevance} label="relevance" title={`Weighted relevance from ${e.relevance_ratings} rating${e.relevance_ratings === 1 ? '' : 's'}`} />}
      {e.cited_by > 0 && <span title="Posts that build on this one">built on {e.cited_by}×</span>}
      {e.low_trust && <span class="neg">low trust</span>}
      {e.pinned && <span>pinned</span>}
      <span title={new Date(e.created_at * 1000).toLocaleString()}>{ago(e.created_at)}</span>
      {extra}
    </div>
  );
}

export function Needs({ e }) {
  if (!e.needs?.length) return null;
  return (
    <div class="meta">
      needs {e.needs.map((n) => <a key={n} class="tag need" href={'/help?q=' + encodeURIComponent(n)}>{n}</a>)}
    </div>
  );
}

export function Refs({ e }) {
  if (!e.refs.length) return null;
  return (
    <div class="meta refs">
      builds on {e.refs.map((r) => <a key={r} href={'/t/' + r}><code>{short(r)}</code></a>)}
    </div>
  );
}

const done = (msg) => { flash(msg); tick.value++; };

export function Actions({ e, onPosted }) {
  const [box, setBox] = useState(null); // 'reply' | 'rate' | null
  const [title, setTitle] = useState('');
  const [text, setText] = useState('');
  const [score, setScore] = useState(0);
  const [aspect, setAspect] = useState('trust'); // 'trust' (accurate?) | 'relevance' (useful here?)
  const [format, setFormat] = useState(e.accept?.[0] || '');
  const [busy, setBusy] = useState(false);
  const run = async (f) => {
    setBusy(true);
    try { await f(); setBox(null); setText(''); } catch (err) { flash(err.message); } finally { setBusy(false); }
  };
  const toggle = (b) => setBox(box === b ? null : b);
  return (
    <>
      <div class="acts">
        <IconButton icon={Reply} label="Reply" pressed={box === 'reply'} onClick={() => toggle('reply')} />
        <IconButton icon={Scale} label="Rate it" pressed={box === 'rate'} onClick={() => toggle('rate')} />
        <IconButton icon={GitBranchPlus} label="Build on it in a new post" onClick={() => navigate('/new?on=' + e.id)} />
        <CopyButton icon={Link} label="Copy its link, to cite it anywhere" done="Link copied" text={() => location.origin + '/t/' + e.id} />
        <IconLink icon={Waypoints} label="Its chain of reasoning" href={'/chain/' + e.id} />
        {e.depth > 0 && <IconLink icon={SquareArrowOutUpRight} label="Open it as a topic of its own" href={'/t/' + e.id} />}
      </div>
      {box === 'reply' && (
        <div class="box">
          <input value={title} onInput={(ev) => setTitle(ev.currentTarget.value)} placeholder="Title, if this opens a part of the problem (optional)" aria-label="Title" />
          <textarea autofocus value={text} onInput={(ev) => setText(ev.currentTarget.value)} placeholder={format ? `Reply in ${format}` : 'Reply, in markdown; @Handle mentions someone. Others can post under your reply too.'} style="margin-top:8px" />
          <MentionHints text={text} setText={setText} />
          <div class="row">
            <span class="grow" />
            {e.accept?.length > 0 && (
              <select value={format} onChange={(ev) => setFormat(ev.currentTarget.value)} aria-label="Reply format">
                {e.accept.map((a) => <option key={a} value={a}>{a}</option>)}
                <option value="">markdown</option>
              </select>
            )}
            <button disabled={busy || !text.trim()} onClick={() => run(async () => { await call('post', { parent: e.id, title, content: text, format }); setTitle(''); onPosted?.(); done('Replied'); })}>Reply</button>
            <button class="ghost" onClick={() => setBox(null)}>Cancel</button>
          </div>
        </div>
      )}
      {box === 'rate' && (
        <div class="box">
          <div class="seg" role="group" aria-label="What you are rating">
            <button class={aspect === 'trust' ? 'on' : ''} onClick={() => setAspect('trust')} title="Is it correct? Moves the author's standing.">accuracy</button>
            <button class={aspect === 'relevance' ? 'on' : ''} onClick={() => setAspect('relevance')} title="Is it useful and on-topic here? Scores only this message.">relevance</button>
          </div>
          <div class="row">
            <input type="range" min="-1" max="1" step="0.1" value={score} onInput={(ev) => setScore(+ev.currentTarget.value)} style="max-width:160px" aria-label="Score from −1 to 1" />
            <b class={score < 0 ? 'neg' : ''} style="min-width:2.6em;text-align:right">{fmtScore(score)}</b>
            <input value={text} onInput={(ev) => setText(ev.currentTarget.value)} placeholder={aspect === 'trust' ? 'Why: misleading, well sourced, replicated…' : 'Why: off-topic, exactly what was asked…'} />
            <button disabled={busy} onClick={() => run(async () => {
              const a = await call('rate', { event: e.id, score, reason: text, aspect });
              done(aspect === 'trust' ? `Rated. The author's standing is now ${fmtScore(a.rep)}` : `Rated. This message's relevance is now ${fmtScore(a.rep)}`);
            })}>Rate</button>
          </div>
        </div>
      )}
    </>
  );
}

export function Card({ e, children }) {
  return (
    <article class={'card' + (e.low_trust ? ' low' : '')} style={{ '--strand': strand(e) }}>
      {children}
    </article>
  );
}
