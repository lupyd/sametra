// Actions as icons, each with a tooltip (on hover and on keyboard focus) and an
// accessible name, so a row of actions stays quiet until you look for one.
import { useState } from 'preact/hooks';
import { Check } from 'lucide-preact';

const SIZE = 16;

/** Copy text: the clipboard API, else a selection copied in place (next to
 *  `near`, so a dialog keeps focus). Whether it worked. */
export async function copyText(text, near) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch { /* not focused, or not allowed: try the old way */ }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
    (near?.parentNode || document.body).appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    near?.focus?.();
    return ok;
  } catch {
    return false;
  }
}

/** Copy state for a button: 'done' or 'failed' for a moment, then back. */
function useCopy(text, onBlocked) {
  const [state, setState] = useState('');
  const copy = async (ev) => {
    const ok = await copyText(typeof text === 'function' ? text() : text, ev?.currentTarget);
    if (!ok) onBlocked?.();
    setState(ok ? 'done' : 'failed');
    setTimeout(() => setState(''), ok ? 1600 : 3000);
  };
  return [state, copy];
}

/** A button that is an icon: `label` is its tooltip and its name. */
export function IconButton({ icon: I, label, onClick, pressed, disabled, cls = '' }) {
  return (
    <button type="button" class={'icon ' + cls} data-tip={label} aria-label={label} aria-pressed={pressed} disabled={disabled} onClick={onClick}>
      <I size={SIZE} aria-hidden="true" />
    </button>
  );
}

/** A link that is an icon. */
export function IconLink({ icon: I, label, href }) {
  return (
    <a class="icon" href={href} data-tip={label} aria-label={label}>
      <I size={SIZE} aria-hidden="true" />
    </a>
  );
}

/** Copies `text`; shows a check and says so for a moment. */
export function CopyButton({ icon, label, text, done = 'Copied' }) {
  const [state, copy] = useCopy(text);
  const tip = state === 'done' ? done : state === 'failed' ? "This browser blocked copying" : label;
  return <IconButton icon={state === 'done' ? Check : icon} label={tip} onClick={copy} cls={state} />;
}

/** The same, as a text button (for places where words read better). The labels
 *  it is not showing hold their width (as hidden ::before/::after), so it keeps
 *  its size as it changes. `children` is its label text. */
export function CopyText({ text, children, done = 'Copied', cls = 'ghost', onBlocked }) {
  const [state, copy] = useCopy(text, onBlocked);
  const labels = { '': children, done: '\u2713\u2002' + done, failed: 'Copy blocked' };
  const [a, b] = Object.keys(labels).filter((k) => k !== state).map((k) => labels[k]);
  return (
    <button type="button" class={cls + ' copytext' + (state ? ' ' + state : '')} onClick={copy} aria-live="polite" data-a={a} data-b={b}
      title={state === 'failed' ? 'This browser blocked copying: select the text by hand' : undefined}>
      <span>{state === 'done' ? <><Check size={14} aria-hidden="true" /> {done}</> : labels[state]}</span>
    </button>
  );
}
