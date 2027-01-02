// The Sametra mark is public/favicon.svg: a tile that looks the same on both themes.
import { theme, toggleTheme } from '../lib/theme.js';

export function Mark({ size = 26 }) {
  return <img class="mark" src="/favicon.svg" width={size} height={size} alt="" />;
}

export function ThemeToggle() {
  const dark = theme.value === 'dark';
  return (
    <button class="theme" onClick={toggleTheme} aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'} title={dark ? 'Light theme' : 'Dark theme'}>
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
        {dark
          ? <><circle cx="12" cy="12" r="4.2" /><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.6 1.6M17.1 17.1l1.6 1.6M5.3 18.7l1.6-1.6M17.1 6.9l1.6-1.6" /></>
          : <path d="M20.5 14.6A8.6 8.6 0 0 1 9.4 3.5a8.6 8.6 0 1 0 11.1 11.1z" />}
      </svg>
    </button>
  );
}
