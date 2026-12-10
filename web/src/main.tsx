import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { AuthGate } from './AuthGate.tsx';
import { takeLoginLinkParam } from './lib/auth.ts';
import { desktopMarker, exposePageHook, takeAskedAction } from './lib/desktop.ts';
import { unsentRecordings, watchUnsentRecordings } from './lib/recording/idbStore.ts';
import { exportedItems } from './lib/storage.ts';
import './styles.css';

const root = document.getElementById('root');
if (!root) throw new Error('#root element missing');

// The desktop shell acts on `<origin>/__easy-study-desktop/<action>` only when this page asked for it (lib/desktop.ts
// desktopAction): installed before anything renders, so the login screen's actions count and a link to that path never
// does.
exposePageHook('__easyStudyAskedAction', takeAskedAction);

// What the next desktop app takes over (DESIGN §24): this page's settings, and whether recorded audio is still only
// here. The shell's eval cannot wait for IndexedDB, so inside the app the count of such recordings is kept from the
// start (the login screen too).
if (desktopMarker()) watchUnsentRecordings();
exposePageHook('__easyStudyExport', () => ({ v: 1, items: exportedItems(), unsentRecordings: unsentRecordings() }));

// A login link (/login?code=…) that did not work redirects to /?login=failed or /?login=limited
// (DESIGN §16): remember it for the login screen and clean the address bar.
const { result: loginLink, cleanUrl } = takeLoginLinkParam(window.location.href);
if (cleanUrl !== null) window.history.replaceState(window.history.state, '', cleanUrl);

createRoot(root).render(
  <StrictMode>
    <AuthGate loginLink={loginLink} />
  </StrictMode>,
);
