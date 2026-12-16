/*
 * Shellport shared sessions, the helper's side in plain JavaScript (browser or Node).
 *
 * It does what the Shellport app does when it joins a shared session: the code holds the room and a
 * secret, a key is made from them, every message is sealed with XChaCha20-Poly1305, and the relay
 * (the sharing PC or the Shellport server) only ever passes the sealed messages on. The secret
 * never leaves the browser: it stays after the # of the link, which is not sent to any server.
 *
 * No library is needed. SHA-256, HKDF and XChaCha20-Poly1305 are written out below because the
 * browser's own crypto is not available on a page served over plain http.
 */
(function (root) {
  'use strict';

  var utf8 = new TextEncoder();

  // ---- SHA-256, HMAC, HKDF ------------------------------------------------------------------

  function primes(n) {
    var out = [];
    for (var c = 2; out.length < n; c++) {
      var ok = true;
      for (var i = 0; i < out.length && out[i] * out[i] <= c; i++) if (c % out[i] === 0) { ok = false; break; }
      if (ok) out.push(c);
    }
    return out;
  }
  // the first 32 bits of the fractional parts of the roots of the first primes
  var K = new Uint32Array(primes(64).map(function (p) { return Math.floor((Math.cbrt(p) % 1) * 4294967296); }));
  var H0 = new Uint32Array(primes(8).map(function (p) { return Math.floor((Math.sqrt(p) % 1) * 4294967296); }));

  function ror(x, n) { return (x >>> n) | (x << (32 - n)); }

  function sha256(data) {
    var h = new Uint32Array(H0);
    var len = data.length;
    var padded = new Uint8Array(((len + 9 + 63) >> 6) << 6);
    padded.set(data);
    padded[len] = 0x80;
    var dv = new DataView(padded.buffer);
    dv.setUint32(padded.length - 8, Math.floor(len / 0x20000000), false);
    dv.setUint32(padded.length - 4, (len << 3) >>> 0, false);
    var w = new Uint32Array(64);
    for (var off = 0; off < padded.length; off += 64) {
      var i;
      for (i = 0; i < 16; i++) w[i] = dv.getUint32(off + 4 * i, false);
      for (i = 16; i < 64; i++) {
        var a15 = w[i - 15], a2 = w[i - 2];
        var s0 = ror(a15, 7) ^ ror(a15, 18) ^ (a15 >>> 3);
        var s1 = ror(a2, 17) ^ ror(a2, 19) ^ (a2 >>> 10);
        w[i] = (w[i - 16] + s0 + w[i - 7] + s1) | 0;
      }
      var a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
      for (i = 0; i < 64; i++) {
        var S1 = ror(e, 6) ^ ror(e, 11) ^ ror(e, 25);
        var ch = (e & f) ^ (~e & g);
        var t1 = (hh + S1 + ch + K[i] + w[i]) | 0;
        var S0 = ror(a, 2) ^ ror(a, 13) ^ ror(a, 22);
        var maj = (a & b) ^ (a & c) ^ (b & c);
        var t2 = (S0 + maj) | 0;
        hh = g; g = f; f = e; e = (d + t1) | 0; d = c; c = b; b = a; a = (t1 + t2) | 0;
      }
      h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
    }
    var out = new Uint8Array(32);
    var odv = new DataView(out.buffer);
    for (var j = 0; j < 8; j++) odv.setUint32(4 * j, h[j], false);
    return out;
  }

  function concat() {
    var n = 0, i;
    for (i = 0; i < arguments.length; i++) n += arguments[i].length;
    var out = new Uint8Array(n), at = 0;
    for (i = 0; i < arguments.length; i++) { out.set(arguments[i], at); at += arguments[i].length; }
    return out;
  }

  function hmac(key, data) {
    if (key.length > 64) key = sha256(key);
    var ipad = new Uint8Array(64), opad = new Uint8Array(64);
    for (var i = 0; i < 64; i++) {
      var k = i < key.length ? key[i] : 0;
      ipad[i] = k ^ 0x36;
      opad[i] = k ^ 0x5c;
    }
    return sha256(concat(opad, sha256(concat(ipad, data))));
  }

  // HKDF-SHA256 with one output block of 32 bytes (all that is needed here)
  function hkdf32(salt, ikm, info) {
    var prk = hmac(salt, ikm);
    return hmac(prk, concat(info, new Uint8Array([1])));
  }

  // ---- ChaCha20, HChaCha20, Poly1305, XChaCha20-Poly1305 ------------------------------------

  function rotl(v, c) { return (v << c) | (v >>> (32 - c)); }

  function quarter(s, a, b, c, d) {
    s[a] = (s[a] + s[b]) | 0; s[d] = rotl(s[d] ^ s[a], 16);
    s[c] = (s[c] + s[d]) | 0; s[b] = rotl(s[b] ^ s[c], 12);
    s[a] = (s[a] + s[b]) | 0; s[d] = rotl(s[d] ^ s[a], 8);
    s[c] = (s[c] + s[d]) | 0; s[b] = rotl(s[b] ^ s[c], 7);
  }

  function rounds(s) {
    for (var i = 0; i < 10; i++) {
      quarter(s, 0, 4, 8, 12); quarter(s, 1, 5, 9, 13); quarter(s, 2, 6, 10, 14); quarter(s, 3, 7, 11, 15);
      quarter(s, 0, 5, 10, 15); quarter(s, 1, 6, 11, 12); quarter(s, 2, 7, 8, 13); quarter(s, 3, 4, 9, 14);
    }
  }

  var SIGMA = [0x61707865, 0x3320646e, 0x79622d32, 0x6b206574];

  function le32(b, at) { return (b[at] | (b[at + 1] << 8) | (b[at + 2] << 16) | (b[at + 3] << 24)) >>> 0; }

  function hchacha20(key, nonce16) {
    var s = new Uint32Array(16), i;
    for (i = 0; i < 4; i++) s[i] = SIGMA[i];
    for (i = 0; i < 8; i++) s[4 + i] = le32(key, 4 * i);
    for (i = 0; i < 4; i++) s[12 + i] = le32(nonce16, 4 * i);
    rounds(s);
    var out = new Uint8Array(32), dv = new DataView(out.buffer);
    var idx = [0, 1, 2, 3, 12, 13, 14, 15];
    for (i = 0; i < 8; i++) dv.setUint32(4 * i, s[idx[i]], true);
    return out;
  }

  // the keystream block for a counter, with a 12-byte nonce
  function chachaBlock(key, counter, nonce12) {
    var st = new Uint32Array(16), i;
    for (i = 0; i < 4; i++) st[i] = SIGMA[i];
    for (i = 0; i < 8; i++) st[4 + i] = le32(key, 4 * i);
    st[12] = counter >>> 0;
    for (i = 0; i < 3; i++) st[13 + i] = le32(nonce12, 4 * i);
    var w = new Uint32Array(st);
    rounds(w);
    var out = new Uint8Array(64), dv = new DataView(out.buffer);
    for (i = 0; i < 16; i++) dv.setUint32(4 * i, (w[i] + st[i]) | 0, true);
    return out;
  }

  function chachaXor(key, counter, nonce12, data) {
    var out = new Uint8Array(data.length);
    for (var off = 0; off < data.length; off += 64) {
      var block = chachaBlock(key, counter++, nonce12);
      var n = Math.min(64, data.length - off);
      for (var i = 0; i < n; i++) out[off + i] = data[off + i] ^ block[i];
    }
    return out;
  }

  function leToBig(b, from, to) {
    var v = 0n;
    for (var i = to - 1; i >= from; i--) v = (v << 8n) | BigInt(b[i]);
    return v;
  }

  function poly1305(key, msg) {
    var P = (1n << 130n) - 5n;
    var r = leToBig(key, 0, 16) & 0x0ffffffc0ffffffc0ffffffc0fffffffn;
    var s = leToBig(key, 16, 32);
    var acc = 0n;
    for (var off = 0; off < msg.length; off += 16) {
      var end = Math.min(off + 16, msg.length);
      var n = leToBig(msg, off, end) + (1n << BigInt(8 * (end - off)));
      acc = ((acc + n) * r) % P;
    }
    acc = (acc + s) & ((1n << 128n) - 1n);
    var out = new Uint8Array(16);
    for (var i = 0; i < 16; i++) { out[i] = Number(acc & 0xffn); acc >>= 8n; }
    return out;
  }

  function macData(ct) {
    var pad = (16 - (ct.length % 16)) % 16;
    var tail = new Uint8Array(16), dv = new DataView(tail.buffer);
    // no associated data: its length is 0, then the length of the ciphertext (64-bit little endian)
    dv.setUint32(8, ct.length >>> 0, true);
    dv.setUint32(12, Math.floor(ct.length / 4294967296), true);
    return concat(ct, new Uint8Array(pad), tail);
  }

  function xchachaSubkey(key, nonce24) {
    var sub = hchacha20(key, nonce24.subarray(0, 16));
    var n12 = new Uint8Array(12);
    n12.set(nonce24.subarray(16, 24), 4);
    return { sub: sub, n12: n12 };
  }

  function sameBytes(a, b) {
    if (a.length !== b.length) return false;
    var d = 0;
    for (var i = 0; i < a.length; i++) d |= a[i] ^ b[i];
    return d === 0;
  }

  /** The nonce (24 bytes) in front of the ciphertext and the 16-byte tag, as the app writes them. */
  function seal(key, plain, nonce) {
    if (!nonce) { nonce = new Uint8Array(24); root.crypto.getRandomValues(nonce); }
    var x = xchachaSubkey(key, nonce);
    var otk = chachaBlock(x.sub, 0, x.n12).subarray(0, 32);
    var ct = chachaXor(x.sub, 1, x.n12, plain);
    var tag = poly1305(otk, macData(ct));
    return concat(nonce, ct, tag);
  }

  /** The plain bytes, or null when the message does not fit this key (wrong code, or changed). */
  function open(key, data) {
    if (data.length < 24 + 16) return null;
    var nonce = data.subarray(0, 24);
    var ct = data.subarray(24, data.length - 16);
    var tag = data.subarray(data.length - 16);
    var x = xchachaSubkey(key, nonce);
    var otk = chachaBlock(x.sub, 0, x.n12).subarray(0, 32);
    if (!sameBytes(poly1305(otk, macData(ct)), tag)) return null;
    return chachaXor(x.sub, 1, x.n12, ct);
  }

  // ---- the code ------------------------------------------------------------------------------

  var ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';

  /** {room, secret} from a code like 1A2B-3C4D-EFGH-JKLM-NPQR-STUV (any case, any separators), or null. */
  function parseCode(text) {
    var clean = String(text || '').replace(/[^A-Za-z0-9]/g, '').toUpperCase();
    if (clean.length !== 24) return null;
    var room = clean.slice(0, 8);
    if (!/^[0-9A-F]{8}$/.test(room)) return null;
    var acc = 0, bits = 0, out = [];
    for (var i = 8; i < clean.length; i++) {
      var v = ALPHABET.indexOf(clean[i]);
      if (v < 0) return null;
      acc = (acc << 5) | v;
      bits += 5;
      if (bits >= 8) { bits -= 8; out.push((acc >> bits) & 255); }
    }
    if (out.length !== 10) return null;
    return { room: room, secret: new Uint8Array(out) };
  }

  function deriveKey(room, secret) {
    return hkdf32(utf8.encode(room), secret, utf8.encode('shellport-share-v1'));
  }

  // ---- the session ---------------------------------------------------------------------------

  var OUTPUT = 0x4f, INPUT = 0x49, HELLO = 0x48, TYPING = 0x57;

  function fromBase64(s) {
    var bin = root.atob(s), out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  /**
   * Joins a shared session. `base` is the address of the relay (http://host:port), `code` the code.
   * Callbacks: onOutput(rows, cols, bytes), onTyping(allowed), onStatus(state, detail) with state
   * "connecting", "live", "ended", "gone" (no such session) or "lost" (the relay does not answer).
   */
  function ShareClient(opts) {
    this.base = String(opts.base).replace(/\/+$/, '');
    var parsed = parseCode(opts.code);
    if (!parsed) throw new Error('This is not a valid code.');
    this.room = parsed.room;
    this.key = deriveKey(parsed.room, parsed.secret);
    this.onOutput = opts.onOutput || function () {};
    this.onTyping = opts.onTyping || function () {};
    this.onStatus = opts.onStatus || function () {};
    this.fetch = opts.fetch || root.fetch.bind(root);
    this.stopped = false;
    this.sending = Promise.resolve();
    this.since = 0;
    this.state = '';
  }

  ShareClient.prototype._status = function (state, detail) {
    if (this.state !== state) { this.state = state; this.onStatus(state, detail || ''); }
  };

  ShareClient.prototype._post = function (plain) {
    var self = this;
    var body = seal(this.key, plain);
    var url = this.base + '/api/v1/share/' + this.room + '/in';
    var send = function () {
      return self.fetch(url, { method: 'POST', body: body, headers: { 'Content-Type': 'application/octet-stream' } });
    };
    // one after the other, so what is typed arrives in the order it was typed
    this.sending = this.sending.then(send, send).then(function (r) { return r; }, function () { return null; });
    return this.sending;
  };

  ShareClient.prototype.start = function () {
    var self = this;
    this._status('connecting');
    this._post(new Uint8Array([HELLO])).then(function (r) {
      if (r && (r.status === 404 || r.status === 410)) self._status('gone');
      else if (!r) self._status('lost');
    });
    this._loop();
  };

  ShareClient.prototype._loop = async function () {
    var failures = 0;
    while (!this.stopped) {
      var r;
      try {
        r = await this.fetch(this.base + '/api/v1/share/' + this.room + '/out?since=' + this.since);
      } catch (e) {
        r = null;
      }
      if (this.stopped) return;
      if (!r) {
        if (++failures > 30) { this._status('lost'); return; }
        await new Promise(function (res) { setTimeout(res, 2000); });
        continue;
      }
      if (r.status === 404 || r.status === 410 || r.status === 403) { this._status('gone'); return; }
      if (!r.ok) {
        if (++failures > 30) { this._status('lost'); return; }
        await new Promise(function (res) { setTimeout(res, 2000); });
        continue;
      }
      failures = 0;
      var v;
      try { v = await r.json(); } catch (e) { continue; }
      var items = v.items || [];
      for (var i = 0; i < items.length; i++) {
        this.since = Math.max(this.since, items[i].seq);
        var m = open(this.key, fromBase64(items[i].data));
        if (!m || m.length === 0) continue;
        if (m[0] === OUTPUT && m.length >= 5) {
          var cols = (m[1] << 8) | m[2], rows = (m[3] << 8) | m[4];
          this._status('live');
          this.onOutput(rows, cols, m.subarray(5));
        } else if (m[0] === TYPING && m.length >= 2) {
          this.onTyping(m[1] === 1);
        }
      }
      if (v.closed) { this._status('ended'); return; }
    }
  };

  /** Types into the shared terminal (only works while the sharing side allows it). */
  ShareClient.prototype.sendInput = function (bytes) {
    if (this.stopped || !bytes || bytes.length === 0) return;
    this._post(concat(new Uint8Array([INPUT]), bytes));
  };

  ShareClient.prototype.stop = function () { this.stopped = true; };

  var api = {
    sha256: sha256, hmac: hmac, hkdf32: hkdf32, seal: seal, open: open, parseCode: parseCode,
    deriveKey: deriveKey, ShareClient: ShareClient, hchacha20: hchacha20, poly1305: poly1305, chachaBlock: chachaBlock
  };
  root.ShellportShare = api;
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
})(typeof window !== 'undefined' ? window : globalThis);
