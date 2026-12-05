// Threads, at the scale of thousands. A thread is the posts directly under one
// post, in the order they were written; a reply to one of them starts a thread
// of its own under it. Each thread loads a page at a time (more as you scroll),
// and is watched live only while its newest message is loaded and on screen:
// when it scrolls away it is dropped, and caught up when it comes back.
import { useEffect, useRef, useState } from 'preact/hooks';
import { call } from '../lib/api.js';
import { flash } from '../lib/state.js';
import { strand } from '../lib/strand.js';
import { watchThread } from '../lib/live.js';
import { Actions, Meta, Needs, Refs } from './Item.jsx';
import { Accepts, Body } from './Body.jsx';
import { MentionHints } from './Mentions.jsx';

/** Messages per page. */
const PAGE = 20;
/** Threads under a message open by themselves this deep; deeper ones wait to be
 *  opened, so a long discussion stays readable. */
const OPEN_DEPTH = 2;

/** [ref, seen, below]: give `ref` to an element; `seen` says whether it is on
 *  screen (or near it, by `margin`), as the browser's IntersectionObserver
 *  reports it (at once, then as you scroll), and `below` whether it is out of
 *  view further down. Without an observer (old browsers, tests), always seen.
 *  A callback ref, so elements that appear later are watched too. */
export function useVisible(margin = '0px') {
  const [el, setEl] = useState(null);
  const [seen, setSeen] = useState(typeof IntersectionObserver === 'undefined');
  const [below, setBelow] = useState(false);
  useEffect(() => {
    if (typeof IntersectionObserver === 'undefined' || !el) return undefined;
    const io = new IntersectionObserver(([x]) => {
      setSeen(x.isIntersecting);
      setBelow(!x.isIntersecting && x.boundingClientRect.top > (x.rootBounds?.bottom ?? innerHeight));
    }, { rootMargin: margin });
    io.observe(el);
    return () => { io.disconnect(); setSeen(false); setBelow(false); };
  }, [el]);
  return [setEl, seen, below];
}

/** The thread under `parent`: its messages in order, a page at a time, live
 *  while its tail is in view. `count` is how many posts it holds at any depth. */
export function ThreadList({ parent, depth = 0, bump = 0 }) {
  const [items, setItems] = useState([]);
  const [more, setMore] = useState(0); // after the last one held
  const [loaded, setLoaded] = useState(false);
  const busy = useRef(false);
  const catchingUp = useRef(false);
  const last = items.length ? items[items.length - 1].id : '';
  const lastRef = useRef('');
  lastRef.current = last;

  const [top, near] = useVisible('600px'); // load a thread just before it shows
  // the tail counts as in view up to a screen below it: new messages push it
  // down as they arrive, and you keep hearing them while you read along
  const [tail, tailSeen, tailBelow] = useVisible('0px 0px 100% 0px');
  // while you read along, live messages push the tail down; once they have
  // pushed it a screen away, watching pauses and this offers the way back
  const [drifted, setDrifted] = useState(false);
  const wasLive = useRef(false);

  // a page: the first, or the next after the last message held
  const page = async () => {
    if (busy.current) return;
    busy.current = true;
    try {
      const r = await call('feed', { parent, sort: 'old', limit: PAGE, after: lastRef.current });
      setItems((have) => {
        const known = new Set(have.map((x) => x.id));
        return [...have, ...r.items.filter((x) => !known.has(x.id))];
      });
      setMore(r.more);
      setLoaded(true);
      lastRef.current = r.items.length ? r.items[r.items.length - 1].id : lastRef.current;
      if (r.more > 0 && catchingUp.current) {
        busy.current = false;
        return page();
      }
    } catch (e) {
      flash(e.message);
    } finally {
      busy.current = false;
    }
  };

  // the page's own thread loads at once; threads under messages as they near the screen
  useEffect(() => { if ((depth === 0 || near) && !loaded) page(); }, [near, loaded]);
  // someone posted here from this page: show it without waiting
  useEffect(() => { if (bump && loaded) page(); }, [bump]);
  // live only while the tail is held and seen; catch up each time it comes back
  const live = loaded && more === 0 && tailSeen;
  useEffect(() => {
    if (!live) {
      if (wasLive.current && tailBelow) setDrifted(true);
      wasLive.current = false;
      return undefined;
    }
    wasLive.current = true;
    setDrifted(false);
    page();
    return watchThread(parent, page);
  }, [live, parent]);
  // the way back: fetch what was missed first, then land where the tail now is
  const jump = async () => {
    setDrifted(false);
    catchingUp.current = true;
    await page();
    catchingUp.current = false;
    requestAnimationFrame(() => document.getElementById('t' + parent)?.scrollIntoView({ block: 'end' }));
  };

  return (
    <div class={depth ? 'replies' : 'thread'} ref={top} id={'r' + parent}>
      {items.map((e) => <Message key={e.id} e={e} depth={depth + 1} />)}
      {more > 0 && <MorePage n={more} load={page} />}
      {loaded && more === 0 && <div class="tail" id={'t' + parent} ref={tail} aria-hidden="true" />}
      {drifted && <button class="drift" onClick={jump}>New messages below: jump to the latest</button>}
      {loaded && more === 0 && <AddToThread parent={parent} onPosted={page} first={items.length === 0} />}
    </div>
  );
}

/** "N more": loads the next page when it scrolls into view, or on click. */
function MorePage({ n, load }) {
  const [ref, seen] = useVisible('300px');
  useEffect(() => { if (seen && typeof IntersectionObserver !== 'undefined') load(); }, [seen]);
  return <button class="link small more-page" ref={ref} onClick={load}>{n} more {n === 1 ? 'message' : 'messages'}</button>;
}

/** One message, with its thread line (which folds it and everything under it)
 *  and the thread of replies under it. */
export function Message({ e, depth }) {
  const target = typeof location !== 'undefined' && location.hash === '#e' + e.id;
  const [open, setOpen] = useState(true);
  const [count, setCount] = useState(e.reply_count);
  const [branch, setBranch] = useState(depth <= OPEN_DEPTH || target);
  const [bump, setBump] = useState(0);
  useEffect(() => setCount(e.reply_count), [e.reply_count]);
  const what = count ? `this message and the ${count === 1 ? 'one' : count} under it` : 'this message';
  const line = (
    <button type="button" class="thread-line" aria-expanded={open} aria-label={open ? `Collapse ${what}` : `Expand ${what}`} title={open ? `Collapse ${what}` : `Expand ${what}`} onClick={() => setOpen(!open)} />
  );
  if (!open) {
    return (
      <div class="reply folded" id={'e' + e.id} style={{ '--strand': strand(e) }}>
        {line}
        <Meta e={e} extra={<button class="link small" onClick={() => setOpen(true)}>{count ? `+${count} ${count === 1 ? 'reply' : 'replies'}` : 'show'}</button>} />
      </div>
    );
  }
  // a reply here starts (or adds to) the thread under this message
  const replied = () => { setCount((c) => c + 1); setBranch(true); setBump((b) => b + 1); };
  return (
    <div class="reply" id={'e' + e.id} style={{ '--strand': strand(e) }}>
      {line}
      <Meta e={e} />
      {e.title && <a class="title" href={'/t/' + e.id}>{e.title}</a>}
      <Body e={e} cls={e.low_trust ? 'muted' : ''} />
      <Accepts e={e} />
      <Needs e={e} />
      <Refs e={e} />
      <Actions e={e} onPosted={replied} />
      {count > 0 && !branch && (
        <button class="link small branch" onClick={() => setBranch(true)}>{count} {count === 1 ? 'reply' : 'replies'} under this</button>
      )}
      {count > 0 && branch && <ThreadList parent={e.id} depth={depth} bump={bump} />}
    </div>
  );
}

/** Keep the conversation going in this thread: a message after the last one
 *  (to answer one message in particular, use its reply). */
function AddToThread({ parent, onPosted, first }) {
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState(false);
  const send = async () => {
    setBusy(true);
    try {
      await call('post', { parent, content: text });
      setText('');
      setOpen(false);
      onPosted();
    } catch (e) {
      flash(e.message);
    } finally {
      setBusy(false);
    }
  };
  if (!open) {
    return <button class="link small add-to-thread" onClick={() => setOpen(true)}>{first ? 'Start the discussion' : 'Add to this thread'}</button>;
  }
  return (
    <div class="box add-box">
      <textarea autofocus value={text} onInput={(ev) => setText(ev.currentTarget.value)} placeholder="Your message, at the end of this thread. Markdown; @Handle mentions someone." aria-label="Message to add to this thread" />
      <MentionHints text={text} setText={setText} />
      <div class="row">
        <span class="grow" />
        <button class="ghost" onClick={() => setOpen(false)}>Cancel</button>
        <button disabled={busy || !text.trim()} onClick={send}>Send</button>
      </div>
    </div>
  );
}
