// Checks the crypto in share-core.js against published test vectors. Run: node selftest.js
const assert = require('assert');
const S = require('./share-core.js');

const hex = (b) => Buffer.from(b).toString('hex');
const bytes = (h) => new Uint8Array(Buffer.from(h, 'hex'));
const text = (s) => new Uint8Array(Buffer.from(s, 'utf8'));

// SHA-256 (FIPS 180-4)
assert.strictEqual(hex(S.sha256(text('abc'))), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
assert.strictEqual(hex(S.sha256(text(''))), 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
assert.strictEqual(hex(S.sha256(text('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq'))), '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1');
const million = new Uint8Array(1000000).fill(0x61);
assert.strictEqual(hex(S.sha256(million)), 'cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0');

// HMAC-SHA256 (RFC 4231, test case 2) and HKDF-SHA256 (RFC 5869, test case 1, first block)
assert.strictEqual(hex(S.hmac(text('Jefe'), text('what do ya want for nothing?'))), '5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843');
assert.strictEqual(hex(S.hkdf32(bytes('000102030405060708090a0b0c'), bytes('0b'.repeat(22)), bytes('f0f1f2f3f4f5f6f7f8f9'))), '3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf');

// ChaCha20 block (RFC 8439, 2.3.2) and Poly1305 (RFC 8439, 2.5.2)
const key = bytes(Array.from({ length: 32 }, (_, i) => i.toString(16).padStart(2, '0')).join(''));
assert.strictEqual(hex(S.chachaBlock(key, 1, bytes('000000090000004a00000000')).subarray(0, 16)), '10f1e7e4d13b5915500fdd1fa32071c4');
assert.strictEqual(hex(S.poly1305(bytes('85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b'), text('Cryptographic Forum Research Group'))), 'a8061dc1305136c6c22b8baf0c0127a9');

// a message sealed here opens here, and not with another key or after a change
const k2 = S.deriveKey('1A2B3C4D', new Uint8Array(10).fill(7));
const sealed = S.seal(k2, text('hello shared terminal'));
assert.strictEqual(Buffer.from(S.open(k2, sealed)).toString(), 'hello shared terminal');
assert.strictEqual(S.open(S.deriveKey('1A2B3C4D', new Uint8Array(10).fill(8)), sealed), null);
const bent = new Uint8Array(sealed); bent[30] ^= 1;
assert.strictEqual(S.open(k2, bent), null);
// long messages (several blocks, not a multiple of 16)
const long = new Uint8Array(100003).map((_, i) => (i * 31 + 7) & 255);
assert.deepStrictEqual(Array.from(S.open(k2, S.seal(k2, long)).subarray(0, 50)), Array.from(long.subarray(0, 50)));
assert.strictEqual(S.open(k2, S.seal(k2, long)).length, long.length);

// codes
const p = S.parseCode('1a2b-3c4d-efgh-jklm-npqr-stuv');
assert.strictEqual(p.room, '1A2B3C4D');
assert.strictEqual(p.secret.length, 10);
assert.ok(S.parseCode('7F3A-91C2-K4WP-QX8M-T2ZD-H6NB'));
assert.strictEqual(S.parseCode('7F3A-91C2-K4WP'), null, 'too short');
assert.strictEqual(S.parseCode('1A2B-3C4D-EFGH-JKLM-NPQR-STU0'), null, '0 is not a letter of the code');
assert.strictEqual(S.parseCode('ZZZZ-ZZZZ-AAAA-AAAA-AAAA-AAAA'), null, 'the room is hexadecimal');
console.log('share-core.js: all checks passed');
