import { useEffect, useRef, useState } from 'preact/hooks';
import { signInWanted } from '../lib/api.js';
import {
  account, browse, createKey, downloadKey, importKey, nodeIsLocal, nsecOf, signIn, signOut, stored,
} from '../lib/identity.js';
import { navigate } from '../lib/router.js';
import { flash, me } from '../lib/state.js';

/** First visit, or a write without an identity: create one, import yours, or just read. */
export function Welcome() {
  const [step, setStep] = useState('choose'); // choose | created | import
  const [made, setMade] = useState(null);
  const first = account.value === null;
  const close = () => {
    signInWanted.value = false;
    if (account.value === null) browse();
  };
  const box = useRef(null);
  useEffect(() => { box.current?.querySelector('button, textarea')?.focus(); }, [step]);
  useEffect(() => {
    const esc = (e) => e.key === 'Escape' && close();
    addEventListener('keydown', esc);
    return () => removeEventListener('keydown', esc);
  }, []);

  return (
    <div class="veil" onClick={(e) => e.target === e.currentTarget && close()}>
      <div class="sheet" role="dialog" aria-modal="true" aria-labelledby="welcome-title" ref={box}>
        {step === 'choose' && (
          <>
            <h2 id="welcome-title">{first ? 'Welcome to Sametra' : 'Sign in to write'}</h2>
            <p>Your identity here is a key, and it stays in this browser. The node you're using never holds it, and the same key works on every Sametra node.</p>
            <div class="choices">
              <button onClick={() => { setMade(createKey()); setStep('created'); }}>Create a new identity</button>
              <button class="ghost" onClick={() => setStep('import')}>I have a key</button>
              {nodeIsLocal() && (
                <button class="ghost" onClick={() => { signIn({ mode: 'node' }); signInWanted.value = false; }}>
                  Use this node's identity
                </button>
              )}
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

/** Show a new key and make sure it's saved before it's used. */
function SaveKey({ a, onDone, onBack }) {
  const [saved, setSaved] = useState(false);
  return (
    <>
      <h2 id="welcome-title">Save your key</h2>
      <p>This is your identity. Keep a copy somewhere safe, like a password manager: if you lose it, nobody can recover it for you, not even this node.</p>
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
      <p>Paste your secret key. It starts with <code>nsec1</code>. It's kept in this browser only.</p>
      <textarea value={text} onInput={(e) => { setText(e.currentTarget.value); setErr(''); }} placeholder="nsec1…" aria-label="Secret key" autocomplete="off" spellcheck={false} />
      {err && <p class="neg small" role="alert">{err}</p>}
      <div class="row">
        <button class="link" onClick={onBack}>Back</button>
        <span class="grow" />
        <button disabled={!text.trim()} onClick={go}>Sign in</button>
      </div>
    </>
  );
}

/** The secret key, hidden until asked, with copy and download. */
function KeyBox({ a }) {
  const [shown, setShown] = useState(false);
  const nsec = nsecOf(a);
  const copy = async () => {
    try { await navigator.clipboard.writeText(nsec); flash('Secret key copied'); } catch { setShown(true); flash('Copying is blocked here: select the key and copy it'); }
  };
  return (
    <div class="keybox">
      <p class="small muted">Secret key (never share it)</p>
      <p class="mono key">{shown ? nsec : 'nsec1' + '•'.repeat(24)}</p>
      <div class="row">
        <button class="ghost" onClick={() => setShown(!shown)}>{shown ? 'Hide' : 'Show'}</button>
        <button class="ghost" onClick={copy}>Copy</button>
        <button class="ghost" onClick={() => downloadKey(a)}>Download</button>
      </div>
    </div>
  );
}

/** /account: who you are here, your key, and signing out. */
export function AccountPage() {
  const a = account.value;
  const [sure, setSure] = useState(false);
  if (!a || a.mode === 'guest') {
    return (
      <div class="panel">
        <h2>You're reading as a guest</h2>
        <p>Create an identity or sign in with your key to post, reply and rate.</p>
        <button onClick={() => (signInWanted.value = true)}>Sign in</button>
      </div>
    );
  }
  if (a.mode === 'node') {
    return (
      <div class="panel">
        <h2>{me.value?.name || 'This node'}</h2>
        <p>You're using this node's own identity, as its owner. Posts are signed by the node.</p>
        <p class="small mono muted">{me.value?.npub}</p>
        <div class="row">
          <a class="btn ghost" href="/me">Your profile</a>
          <button class="ghost" onClick={signOut}>Switch identity</button>
        </div>
      </div>
    );
  }
  return (
    <>
      <div class="panel">
        <h2>{me.value?.name || 'Your identity'}</h2>
        <p>Your key lives in this browser. To use another node or device, sign in there with the same secret key.</p>
        {!stored.value && <p class="neg small">This browser won't store it, so you'll be signed out when you close the page. Save your key before then.</p>}
        <p class="small muted">Public key (share it)</p>
        <p class="mono small">{a.npub}</p>
        <KeyBox a={a} />
        <div class="row"><a class="btn ghost" href="/me">Your profile</a></div>
      </div>
      <div class="panel">
        <h3>Sign out</h3>
        {!sure
          ? <><p class="small">Removes your key from this browser. Your posts stay on the network.</p><button class="ghost" onClick={() => setSure(true)}>Sign out</button></>
          : <><p class="small"><b>Have you saved your secret key?</b> Without it you can't sign in as yourself again, here or anywhere.</p>
            <div class="row"><button class="ghost" onClick={() => setSure(false)}>Cancel</button><button class="danger" onClick={() => { signOut(); navigate('/'); flash('Signed out'); }}>Sign out</button></div></>}
      </div>
    </>
  );
}
