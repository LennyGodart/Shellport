// Joins a shared session the way the browser page does, for the app's checks.
// Usage: node viewer-e2e.js <relay address> <code> <text to type> [seconds]
// Prints one line of JSON: what the shared terminal showed, whether typing was allowed, the last state.
const S = require('./share-core.js');

const [, , base, code, typed, seconds] = process.argv;
let screen = '';
let typingAllowed = null;
let state = '';
let size = null;

const client = new S.ShareClient({
  base,
  code,
  onOutput: (rows, cols, bytes) => {
    size = [rows, cols];
    screen += Buffer.from(bytes).toString('utf8');
  },
  onTyping: (ok) => {
    typingAllowed = ok;
    if (ok && typed) client.sendInput(Buffer.from(typed, 'utf8'));
  },
  onStatus: (s) => { state = s; },
});
client.start();

setTimeout(() => {
  console.log(JSON.stringify({ screen, typingAllowed, state, size }));
  client.stop();
  process.exit(0);
}, Number(seconds || 4) * 1000);
