/* The page of a shared Shellport session: shows the shared terminal in the browser (see share-core.js). */
(function () {
  'use strict';

  var S = window.ShellportShare;
  var german = (navigator.language || '').toLowerCase().indexOf('de') === 0;
  var T = german
    ? {
        title: 'Geteilte Shellport-Sitzung',
        connecting: 'Verbinde …',
        live: 'Live',
        typing: 'Live · du kannst tippen',
        watching: 'Live · nur zuschauen',
        ended: 'Das Teilen wurde beendet.',
        gone: 'Diese Sitzung gibt es nicht (mehr). Der Link ist abgelaufen oder gehört zu einem anderen Server.',
        lost: 'Die Verbindung zum Teilenden ist abgebrochen.',
        nocode: 'Dieser Link ist unvollständig: Es fehlt der Code nach dem #. Bitte den ganzen Link kopieren.',
        open: 'In Shellport öffnen',
        note: 'Alles ist Ende-zu-Ende verschlüsselt. Der Schlüssel steckt nach dem # im Link und verlässt diesen Browser nicht.'
      }
    : {
        title: 'Shared Shellport session',
        connecting: 'Connecting …',
        live: 'Live',
        typing: 'Live · you can type',
        watching: 'Live · watching only',
        ended: 'Sharing has ended.',
        gone: 'This session does not exist (any more). The link has expired or belongs to another server.',
        lost: 'The connection to the sharing side was lost.',
        nocode: 'This link is incomplete: the code after the # is missing. Please copy the whole link.',
        open: 'Open in Shellport',
        note: 'Everything is end-to-end encrypted. The key is the part after the # of the link and never leaves this browser.'
      };

  var $ = function (id) { return document.getElementById(id); };
  var statusEl = $('status'), dot = $('dot'), message = $('message'), stage = $('stage'), openApp = $('open-app');
  document.title = T.title;
  document.documentElement.lang = german ? 'de' : 'en';
  $('note').textContent = T.note;

  function setStatus(text, kind) {
    statusEl.textContent = text;
    dot.className = 'dot ' + kind;
  }
  function showMessage(text) {
    message.textContent = text;
    message.hidden = false;
    stage.hidden = true;
  }

  var code = '';
  try { code = decodeURIComponent((location.hash || '').replace(/^#/, '')); } catch (e) { code = ''; }
  if (!S.parseCode(code)) {
    setStatus(T.nocode, 'bad');
    showMessage(T.nocode);
    return;
  }

  // the same session in the Shellport app, for whoever has it
  openApp.textContent = T.open;
  openApp.href = 'shellport://join?server=' + encodeURIComponent(location.origin) + '&code=' + encodeURIComponent(code);
  openApp.hidden = false;

  var term = new window.Terminal({
    cols: 80,
    rows: 24,
    cursorBlink: true,
    scrollback: 2000,
    fontFamily: '"Source Code Pro", Consolas, "Cascadia Mono", Menlo, "DejaVu Sans Mono", monospace',
    fontSize: 14,
    theme: { background: '#1b1d2b', foreground: '#e8e9f0', cursor: '#e8e9f0' }
  });
  term.open($('term'));

  var typing = false;
  var utf8 = new TextEncoder();

  // the terminal keeps the size of the shared one; a narrow screen gets a smaller font
  function fit(cols) {
    var width = stage.clientWidth - 44;
    var size = Math.floor(width / (cols * 0.62));
    size = Math.max(8, Math.min(16, size));
    if (term.options.fontSize !== size) term.options.fontSize = size;
  }

  var client = new S.ShareClient({
    base: location.origin,
    code: code,
    onOutput: function (rows, cols, bytes) {
      if (term.cols !== cols || term.rows !== rows) {
        term.resize(cols, rows);
        fit(cols);
      }
      term.write(bytes);
    },
    onTyping: function (allowed) {
      typing = allowed;
      if (client.state === 'live') setStatus(allowed ? T.typing : T.watching, 'live');
    },
    onStatus: function (state) {
      if (state === 'connecting') setStatus(T.connecting, 'wait');
      else if (state === 'live') setStatus(typing ? T.typing : T.live, 'live');
      else if (state === 'ended') setStatus(T.ended, 'bad');
      else if (state === 'gone') { setStatus(T.gone, 'bad'); showMessage(T.gone); }
      else if (state === 'lost') setStatus(T.lost, 'bad');
    }
  });

  term.onData(function (d) {
    if (typing) client.sendInput(utf8.encode(d));
  });
  window.addEventListener('resize', function () { fit(term.cols); });
  client.start();
})();
