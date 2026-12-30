import { useEffect, useRef, useState } from 'preact/hooks';
import { signInWanted } from '../lib/api.js';
import {
  account, browse, createKey, downloadKey, importKey, nsecOf, signIn, signOut, stored, wordsOf,
} from '../lib/identity.js';
import { navigate } from '../lib/router.js';
import { flash } from '../lib/state.js';
import { CopyText } from './Icon.jsx';

/** Create an identity or import yours. Opens only when someone asks for it, or
 *  tries to write without an identity; `signInWanted` can name the step. */
export function SignIn() {
  const want = signInWanted.value;
  const [step, setStep] = useState(want === 'created' || want === 'import' ? want : 'choose'); // choose | created | import
  const [made, setMade] = useState(() => (want === 'created' ? createKey() : null));
  const close = () => (signInWanted.value = false);
  const box = useRef(null);
  useModal(box, close, step);

  return (
    <div class="veil" onClick={(e) => e.target === e.currentTarget && close()}>
      <div class="sheet" role="dialog" aria-modal="true" aria-labelledby="welcome-title" ref={box} tabIndex={-1}>
        {step === 'choose' && (
          <>
            <h2 id="welcome-title">Sign in to write</h2>
            <p>Your identity here is a key, and it stays in this browser. The node you're using never holds it, and the same key works on every Sametra node.</p>
            <div class="choices">
              <button onClick={() => { setMade(createKey()); setStep('created'); }}>Create a new identity</button>
              <button class="ghost" onClick={() => setStep('import')}>I have a key</button>
            </div>
            <button class="link small" onClick={close}>Just read for now</button>
          </>
        )}
        {step === 'created' && made && <SaveKey a={made} onDone={() => { signIn(made); signInWanted.value = false; navigate('/me'); flash('Signed in. Add a name so people know who you are.'); }} onBack={() => setStep('choose')} />}
        {step === 'import' && <ImportKey onBack={() => setStep('choose')} />}
      </div>
    </div>
  );
}

/** A modal dialog's manners: the page behind it doesn't scroll, focus starts in
 *  it and can't leave it (Tab wraps), Escape closes it, and focus goes back where
 *  it was when it closes. `step` moves focus to the new content. */
function useModal(ref, close, step) {
  useEffect(() => {
    const before = document.activeElement;
    const { overflow } = document.body.style;
    document.body.style.overflow = 'hidden';
    const keys = (e) => {
      if (e.key === 'Escape') { e.preventDefault(); close(); return; }
      if (e.key !== 'Tab' || !ref.current) return;
      const all = [...ref.current.querySelectorAll('button:not([disabled]), textarea, input, a[href]')];
      if (!all.length) return;
      const [first, last] = [all[0], all[all.length - 1]];
      if (e.shiftKey && (document.activeElement === first || document.activeElement === ref.current)) { e.preventDefault(); last.focus(); }
      else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
    };
    // focus that wanders out (a click on the page behind) comes back
    const keep = (e) => { if (ref.current && !ref.current.contains(e.target)) ref.current.focus(); };
    addEventListener('keydown', keys);
    document.addEventListener('focusin', keep);
    return () => {
      document.body.style.overflow = overflow;
      removeEventListener('keydown', keys);
      document.removeEventListener('focusin', keep);
      before?.focus?.();
    };
  }, []);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.scrollTop = 0;
    // the field to type in, if the step has one; else the dialog, so a screen
    // reader starts at its title and Tab goes to its first button
    (el.querySelector('textarea') || el).focus();
  }, [step]);
}

/** Show a new key and make sure it's saved before it's used. */
function SaveKey({ a, onDone, onBack }) {
  const [saved, setSaved] = useState(false);
  return (
    <>
      <h2 id="welcome-title">Save your key</h2>
      <p>These 24 words are your identity. Write them down, or keep them in a password manager: <b>this is the only time they are shown</b>, and if you lose them, nobody can recover them for you, not even this node.</p>
      <KeyBox a={a} />
      <label class="small check"><input type="checkbox" checked={saved} onChange={(e) => setSaved(e.currentTarget.checked)} /> I've saved my key</label>
      <div class="row">
        <button class="link" onClick={onBack}>Back</button>
        <span class="grow" />
        <button disabled={!saved} onClick={onDone}>Continue</button>
      </div>
    </>
  );
}

function ImportKey({ onBack }) {
  const [text, setText] = useState('');
  const [err, setErr] = useState('');
  const go = () => {
    try {
      signIn(importKey(text));
      signInWanted.value = false;
      flash('Signed in');
    } catch (e) {
      setErr(e.message);
    }
  };
  return (
    <>
      <h2 id="welcome-title">Sign in with your key</h2>
      <p>Type your 24 words, or paste your secret key (it starts with <code>nsec1</code>). It's kept in this browser only.</p>
      <textarea value={text} onInput={(e) => { setText(e.currentTarget.value); setErr(''); }} placeholder="24 words, or nsec1…" aria-label="Your 24 words or secret key" autocomplete="off" autocapitalize="off" spellcheck={false} rows={4} />
      {err && <p class="neg small" role="alert">{err}</p>}
      <div class="row">
        <button class="link" onClick={onBack}>Back</button>
        <span class="grow" />
        <button disabled={!text.trim()} onClick={go}>Sign in</button>
      </div>
    </>
  );
}

/** The new secret key as 24 numbered words, hidden until asked, with copy and
 *  download. Only while saving a new key: the app never shows it after that. */
function KeyBox({ a }) {
  const [shown, setShown] = useState(false);
  const words = wordsOf(a);
  return (
    <div class="keybox">
      <p class="small muted">Your secret key (never share it)</p>
      <ol class={'words' + (shown ? '' : ' hidden')} aria-label={shown ? 'Your 24 key words' : 'Your key words, hidden'}>
        {words.map((w, i) => <li key={i}><span class="n" aria-hidden="true">{i + 1}</span>{shown ? w : '•••••'}</li>)}
      </ol>
      <div class="row flow">
        <button class="ghost" onClick={() => setShown(!shown)} aria-pressed={shown}>{shown ? 'Hide words' : 'Show words'}</button>
        <CopyText text={() => words.join(' ')} done="Words copied" onBlocked={() => !shown && setShown(true)}>Copy words</CopyText>
        <button class="ghost" onClick={() => downloadKey(a)}>Download</button>
        <CopyText text={() => nsecOf(a)} done="nsec copied" cls="link small">Copy as nsec</CopyText>
      </div>
    </div>
  );
}

/** Your identity, on your profile: the public key, and signing out. The secret
 *  key is shown once, when it is made (to save it); after that this app never
 *  shows it again, so nobody at your screen can read it off a page. */
export function YourKey() {
  const a = account.value;
  const [sure, setSure] = useState(false);
  if (!a || a.mode !== 'key') return null;
  return (
    <>
      <h3 class="section">Your identity</h3>
      <div class="panel">
        <p class="small">Your key signs everything you post. To use another node or device, sign in there with the 24 words you saved.</p>
        {!stored.value && <p class="neg small">This browser won't store it, so you'll be signed out when you close the page.</p>}
        <p class="small muted">Public key (share it)</p>
        <p class="mono small">{a.npub}</p>
        {!sure
          ? <div class="row"><span class="small muted grow">Signing out removes your key from this browser. Your posts stay on the network.</span><button class="ghost" onClick={() => setSure(true)}>Sign out</button></div>
          : <><p class="small"><b>Have you saved your 24 words?</b> This app won't show them again, and without them you can't sign in as yourself, here or anywhere.</p>
            <div class="row"><span class="grow" /><button class="ghost" onClick={() => setSure(false)}>Cancel</button><button class="danger" onClick={() => { signOut(); navigate('/'); flash('Signed out'); }}>Sign out</button></div></>}
      </div>
    </>
  );
}

/** Someone new can browse at once: a small tab in the corner says they are a
 *  guest and opens, when they want it, into how to take part. Hiding it is
 *  remembered; the header keeps its Sign in. */
export function GuestNote() {
  const [open, setOpen] = useState(false);
  const tab = useRef(null);
  if (account.value !== null) return null;
  const shut = () => { setOpen(false); tab.current?.focus(); };
  return (
    <div class="guest" onKeyDown={(e) => e.key === 'Escape' && open && shut()}>
      {open && (
        <section id="guest-note" aria-label="Reading as a guest">
          <p>Read as much as you like. To post, reply or rate you need an identity: a key that stays in this browser. There is no email or password.</p>
          <div class="row">
            <button onClick={() => (signInWanted.value = 'created')}>Create an identity</button>
            <button class="ghost" onClick={() => (signInWanted.value = 'import')}>I have a key</button>
          </div>
          <button class="link small" onClick={browse}>Don't show this again</button>
        </section>
      )}
      <button class="tab" ref={tab} aria-expanded={open} aria-controls="guest-note" onClick={() => setOpen(!open)}>
        Reading as a guest
        <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d={open ? 'M2 4l4 4 4-4' : 'M2 8l4-4 4 4'} fill="none" stroke="currentColor" stroke-width="1.6" /></svg>
      </button>
    </div>
  );
}

/** Reading as a guest: how to take part. */
export function GuestPanel() {
  return (
    <div class="panel">
      <h2>You're reading as a guest</h2>
      <p>Create an identity or sign in with your key to post, reply and rate.</p>
      <button onClick={() => (signInWanted.value = true)}>Sign in</button>
    </div>
  );
}
