#!/bin/sh
# Installe Inser (macOS, puce Apple) depuis son catalogue signé, avec les contrôles de sa mise à
# jour automatique. Destination : la racine du bucket R2 inser-releases.
#
#   curl -fsSL https://inser-releases.pulseview.app/install.sh | sh
#   curl -fsSL https://inser-releases.pulseview.app/install.sh | sh -s -- --channel latest
#
# Options : --channel stable|latest (Stable par défaut), --no-launch, --help.
# Notice : docs/installation-commande.md du dépôt inser-native.
#
# Rien ne touche /Applications ni ~/Applications avant que tout ceci soit vérifié :
#  1. le catalogue du canal, signé Ed25519 par l'une des clés publiques épinglées ci-dessous (les
#     mêmes que l'app, crates/inser-core/src/catalog.rs), lu au format de l'app ;
#  2. la taille et le SHA-256 de l'archive, avant toute extraction ;
#  3. ses noms (tout sous inser.app/), puis l'extraction dans un dossier privé : fichiers et
#     dossiers seulement, ni lien, ni lien dur, ni setuid, taille décompressée bornée ;
#  4. identifiant dev.inser.app, version et build du catalogue, signature Developer ID
#     (codesign, exigence Apple, équipe, horodatage, runtime) et évaluation Gatekeeper (notarisée).
# L'ancienne app n'est retirée qu'une fois la nouvelle en place et vérifiée ; sinon elle revient,
# y compris après une interruption (reprise au lancement suivant).
#
# Aucune variable d'environnement ne remplace les épingles, les adresses ou les outils.

# >>> épingles
SYSTEM_APPS='/Applications'
CURL='/usr/bin/curl'
OSASCRIPT='/usr/bin/osascript'
CODESIGN='/usr/bin/codesign'
SPCTL='/usr/sbin/spctl'
OPEN='/usr/bin/open'
PS='/bin/ps'
UNAME='/usr/bin/uname'
SYSCTL='/usr/sbin/sysctl'
ID='/usr/bin/id'
# <<< épingles

PLISTBUDDY='/usr/libexec/PlistBuddy'
BUNDLE_ID='dev.inser.app'
RELEASES='https://inser-releases.pulseview.app/'
TARGET='aarch64-apple-darwin'
# L'enveloppe d'un catalogue (la publication la garde sous 64 Kio), une archive (comme l'app),
# l'archive décompressée, le nombre d'entrées.
ENVELOPE_LIMIT=262144
ARCHIVE_LIMIT=536870912
UNPACKED_LIMIT=2147483648
ENTRY_LIMIT=100000

lang_fr=0

say() {
    if [ "$lang_fr" = 1 ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

warn() {
    say "$1" "$2" >&2
}

# Refus ou échec : le message, puis la sortie (le piège EXIT défait ce qui doit l'être).
fail() {
    say "Inser installer: $1" "installation d'Inser : $2" >&2
    exit 1
}

usage() {
    say "Usage: install.sh [--channel stable|latest] [--no-launch]
Installs the latest Inser for Mac with Apple silicon from its signed catalog
(Stable by default) into /Applications, or ~/Applications if /Applications is not writable." \
"Usage : install.sh [--channel stable|latest] [--no-launch]
Installe le dernier Inser pour Mac à puce Apple depuis son catalogue signé
(Stable par défaut) dans /Applications, ou ~/Applications si /Applications n'est pas inscriptible."
}

usage_error() {
    say "Inser installer: unexpected argument: $1" "installation d'Inser : argument inattendu : $1" >&2
    usage >&2
    exit 2
}

exists() {
    [ -e "$1" ] || [ -L "$1" ]
}

# Le glob conserve le nom réellement présent, même sur un volume insensible à la
# casse. Sur un volume sensible, deux variantes sont deux installations distinctes.
find_bundle() {
    found_bundle=
    for candidate in "$1"/[Ii]nser.app; do
        case ${candidate##*/} in Inser.app | inser.app) ;; *) continue ;; esac
        [ -z "$found_bundle" ] ||
            fail "both Inser.app and inser.app exist in $1; keep only one, then run again." \
                "Inser.app et inser.app existent dans $1 : n'en gardez qu'un, puis relancez."
        found_bundle=$candidate
    done
}

first_line() {
    line_read=
    if [ -f "$1" ]; then IFS= read -r line_read <"$1" || :; fi
    printf '%s' "$line_read"
}

plist_get() {
    "$PLISTBUDDY" -c "Print :$2" "$1" </dev/null 2>/dev/null
}

is_team() {
    case $1 in
        [A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9][A-Z0-9]) return 0 ;;
    esac
    return 1
}

# x.y.z, sans zéro de tête, 9 chiffres au plus par nombre : v1 v2 v3.
split_version() {
    case $1 in *[!0-9.]* | .* | *. | *..*) return 1 ;; esac
    v1=${1%%.*}
    v_rest=${1#*.}
    v2=${v_rest%%.*}
    v3=${v_rest#*.}
    [ "$v1.$v2.$v3" = "$1" ] || return 1
    for v_part in "$v1" "$v2" "$v3"; do
        case $v_part in '' | ??????????* | 0?*) return 1 ;; esac
    done
}

# $1 est strictement plus récente que $2 (toutes deux vérifiées par split_version).
version_gt() {
    split_version "$1" || return 2
    a1=$v1 a2=$v2 a3=$v3
    split_version "$2" || return 2
    [ "$a1" -gt "$v1" ] && return 0
    [ "$a1" -lt "$v1" ] && return 1
    [ "$a2" -gt "$v2" ] && return 0
    [ "$a2" -lt "$v2" ] && return 1
    [ "$a3" -gt "$v3" ]
}

channel_label() {
    if [ "$channel" = latest ]; then
        if [ "$lang_fr" = 1 ]; then chan=Dernière; else chan=Latest; fi
    else
        chan=Stable
    fi
}

# Le vérificateur du catalogue : signature Ed25519 (SHA-512 compris) et format de l'app, en
# JavaScript sans dépendance, exécuté par osascript (JavaScriptCore du système).
write_verifier() {
    cat >"$1" <<'INSER_VERIFIER'
'use strict';
var PUBLIC_KEYS = ['387bcd0b3cbf0c15d24f96c74dfb3813a14caeadf98558618677c68798c3a6ab', '0af18e570e88f58132ac29126159c614d756224d580220b6c20473a7762ee9d4'];
var PRODUCT = 'inser';
var TARGET = 'aarch64-apple-darwin';
var RELEASES = 'https://inser-releases.pulseview.app/';
var ARCHIVE_LIMIT = 536870912n;
var ENVELOPE_LIMIT = 262144;
var U64_MAX = 18446744073709551615n;
var U32_MAX = 4294967295n;

function Refusal(code) { this.code = code; }
function refuse(code) { throw new Refusal(code); }
function own(object, key) { return Object.prototype.hasOwnProperty.call(object, key) ? object[key] : undefined; }

function hexToBytes(text, count) {
  if (typeof text !== 'string' || text.length % 2 !== 0 || (count !== undefined && text.length !== count * 2)) return null;
  if (!/^[0-9a-fA-F]*$/.test(text)) return null;
  var out = new Uint8Array(text.length / 2);
  for (var k = 0; k < out.length; k++) out[k] = parseInt(text.substr(k * 2, 2), 16);
  return out;
}

// UTF-8 strict (comme serde_json::from_slice) : ni surlong, ni demi-paire, ni au-delà de U+10FFFF.
function utf8Decode(bytes) {
  var parts = [], i = 0, n = bytes.length;
  while (i < n) {
    var b = bytes[i], cp, need, min;
    if (b < 0x80) { cp = b; need = 0; min = 0; }
    else if (b >= 0xC2 && b <= 0xDF) { cp = b & 0x1F; need = 1; min = 0x80; }
    else if (b >= 0xE0 && b <= 0xEF) { cp = b & 0x0F; need = 2; min = 0x800; }
    else if (b >= 0xF0 && b <= 0xF4) { cp = b & 0x07; need = 3; min = 0x10000; }
    else return null;
    if (i + need >= n && need > 0) return null;
    for (var k = 1; k <= need; k++) {
      var c = bytes[i + k];
      if ((c & 0xC0) !== 0x80) return null;
      cp = cp * 64 + (c & 0x3F);
    }
    if (cp < min || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) return null;
    if (cp >= 0x10000) { cp -= 0x10000; parts.push(String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF))); }
    else parts.push(String.fromCharCode(cp));
    i += need + 1;
  }
  return parts.join('');
}

function utf8Encode(text) {
  var out = [];
  for (var i = 0; i < text.length; i++) {
    var c = text.charCodeAt(i);
    if (c >= 0xD800 && c <= 0xDBFF) {
      var d = text.charCodeAt(i + 1);
      if (!(d >= 0xDC00 && d <= 0xDFFF)) return null;
      c = 0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00);
      i++;
    } else if (c >= 0xDC00 && c <= 0xDFFF) return null;
    if (c < 0x80) out.push(c);
    else if (c < 0x800) out.push(0xC0 | c >> 6, 0x80 | c & 63);
    else if (c < 0x10000) out.push(0xE0 | c >> 12, 0x80 | c >> 6 & 63, 0x80 | c & 63);
    else out.push(0xF0 | c >> 18, 0x80 | c >> 12 & 63, 0x80 | c >> 6 & 63, 0x80 | c & 63);
  }
  return new Uint8Array(out);
}

// JSON strict : nombres gardés tels qu'écrits, clé en double, demi-paire, caractère de contrôle,
// profondeur de plus de 128 ou texte après la valeur refusés (code `code`).
function parseJson(text, code) {
  var i = 0, number = /-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?/y;
  function bad() { refuse(code); }
  function space() {
    while (i < text.length) {
      var c = text.charCodeAt(i);
      if (c === 32 || c === 9 || c === 10 || c === 13) i++; else break;
    }
  }
  function hex4() {
    var h = text.substr(i, 4);
    if (!/^[0-9a-fA-F]{4}$/.test(h)) bad();
    i += 4;
    return parseInt(h, 16);
  }
  function string() {
    i++;
    var out = '', start = i;
    for (;;) {
      if (i >= text.length) bad();
      var c = text.charCodeAt(i);
      if (c === 34) { out += text.slice(start, i); i++; return out; }
      if (c < 0x20) bad();
      if (c !== 92) { i++; continue; }
      out += text.slice(start, i);
      var e = text.charAt(i + 1);
      i += 2;
      if (e === '"') out += '"';
      else if (e === '\\') out += '\\';
      else if (e === '/') out += '/';
      else if (e === 'b') out += '\b';
      else if (e === 'f') out += '\f';
      else if (e === 'n') out += '\n';
      else if (e === 'r') out += '\r';
      else if (e === 't') out += '\t';
      else if (e === 'u') {
        var unit = hex4();
        if (unit >= 0xD800 && unit <= 0xDBFF) {
          if (text.charAt(i) !== '\\' || text.charAt(i + 1) !== 'u') bad();
          i += 2;
          var low = hex4();
          if (low < 0xDC00 || low > 0xDFFF) bad();
          out += String.fromCharCode(unit, low);
        } else if (unit >= 0xDC00 && unit <= 0xDFFF) bad();
        else out += String.fromCharCode(unit);
      } else bad();
      start = i;
    }
  }
  function value(depth) {
    if (depth > 128) bad();
    space();
    var c = text.charAt(i);
    if (c === '{') {
      i++;
      var object = Object.create(null);
      space();
      if (text.charAt(i) === '}') { i++; return { t: 'o', v: object }; }
      for (;;) {
        space();
        if (text.charAt(i) !== '"') bad();
        var key = string();
        if (Object.prototype.hasOwnProperty.call(object, key)) bad();
        space();
        if (text.charAt(i) !== ':') bad();
        i++;
        object[key] = value(depth + 1);
        space();
        if (text.charAt(i) === ',') { i++; continue; }
        if (text.charAt(i) === '}') { i++; return { t: 'o', v: object }; }
        bad();
      }
    }
    if (c === '[') {
      i++;
      var array = [];
      space();
      if (text.charAt(i) === ']') { i++; return { t: 'a', v: array }; }
      for (;;) {
        array.push(value(depth + 1));
        space();
        if (text.charAt(i) === ',') { i++; continue; }
        if (text.charAt(i) === ']') { i++; return { t: 'a', v: array }; }
        bad();
      }
    }
    if (c === '"') return { t: 's', v: string() };
    if (text.substr(i, 4) === 'true') { i += 4; return { t: 'b', v: true }; }
    if (text.substr(i, 5) === 'false') { i += 5; return { t: 'b', v: false }; }
    if (text.substr(i, 4) === 'null') { i += 4; return { t: 'z', v: null }; }
    number.lastIndex = i;
    var m = number.exec(text);
    if (!m || m.index !== i || m[0] === '' || m[0] === '-') bad();
    i += m[0].length;
    return { t: 'n', v: m[0] };
  }
  var result = value(0);
  space();
  if (i !== text.length) bad();
  return result;
}

// --- SHA-512 (FIPS 180-4), constantes recalculées : racines cubiques et carrées des premiers nombres premiers.
var SHA_K = null, SHA_H = null;
function iroot(n, k) {
  var x = 1n << BigInt(Math.ceil(n.toString(2).length / k) + 1);
  var kb = BigInt(k);
  for (;;) {
    var y = ((kb - 1n) * x + n / (x ** (kb - 1n))) / kb;
    if (y >= x) return x;
    x = y;
  }
}
function shaConstants() {
  if (SHA_K) return;
  var primes = [], c = 2;
  while (primes.length < 80) {
    var prime = true;
    for (var q = 0; q < primes.length && primes[q] * primes[q] <= c; q++) if (c % primes[q] === 0) { prime = false; break; }
    if (prime) primes.push(c);
    c++;
  }
  var mask = (1n << 64n) - 1n;
  SHA_K = new Int32Array(160);
  SHA_H = new Int32Array(16);
  for (var t = 0; t < 80; t++) {
    var v = iroot(BigInt(primes[t]) << 192n, 3) & mask;
    SHA_K[2 * t] = Number(v >> 32n) | 0;
    SHA_K[2 * t + 1] = Number(v & 0xffffffffn) | 0;
  }
  for (t = 0; t < 8; t++) {
    v = iroot(BigInt(primes[t]) << 128n, 2) & mask;
    SHA_H[2 * t] = Number(v >> 32n) | 0;
    SHA_H[2 * t + 1] = Number(v & 0xffffffffn) | 0;
  }
}
function sha512(message) {
  shaConstants();
  var len = message.length, total = Math.ceil((len + 17) / 128) * 128, TWO32 = 4294967296;
  var m = new Uint8Array(total);
  m.set(message);
  m[len] = 0x80;
  var bits = len * 8, bitsHigh = Math.floor(bits / TWO32);
  m[total - 8] = bitsHigh >>> 24 & 255; m[total - 7] = bitsHigh >>> 16 & 255; m[total - 6] = bitsHigh >>> 8 & 255; m[total - 5] = bitsHigh & 255;
  m[total - 4] = bits >>> 24 & 255; m[total - 3] = bits >>> 16 & 255; m[total - 2] = bits >>> 8 & 255; m[total - 1] = bits & 255;
  var H = new Int32Array(SHA_H), Wh = new Int32Array(80), Wl = new Int32Array(80);
  for (var off = 0; off < total; off += 128) {
    var t, j, xh, xl, lo;
    for (t = 0; t < 16; t++) {
      j = off + t * 8;
      Wh[t] = m[j] << 24 | m[j + 1] << 16 | m[j + 2] << 8 | m[j + 3];
      Wl[t] = m[j + 4] << 24 | m[j + 5] << 16 | m[j + 6] << 8 | m[j + 7];
    }
    for (t = 16; t < 80; t++) {
      xh = Wh[t - 15]; xl = Wl[t - 15];
      var s0h = (xh >>> 1 | xl << 31) ^ (xh >>> 8 | xl << 24) ^ (xh >>> 7);
      var s0l = (xl >>> 1 | xh << 31) ^ (xl >>> 8 | xh << 24) ^ (xl >>> 7 | xh << 25);
      xh = Wh[t - 2]; xl = Wl[t - 2];
      var s1h = (xh >>> 19 | xl << 13) ^ (xl >>> 29 | xh << 3) ^ (xh >>> 6);
      var s1l = (xl >>> 19 | xh << 13) ^ (xh >>> 29 | xl << 3) ^ (xl >>> 6 | xh << 26);
      lo = (s1l >>> 0) + (Wl[t - 7] >>> 0) + (s0l >>> 0) + (Wl[t - 16] >>> 0);
      Wh[t] = (s1h + Wh[t - 7] + s0h + Wh[t - 16] + Math.floor(lo / TWO32)) | 0;
      Wl[t] = lo | 0;
    }
    var ah = H[0], al = H[1], bh = H[2], bl = H[3], ch = H[4], cl = H[5], dh = H[6], dl = H[7];
    var eh = H[8], el = H[9], fh = H[10], fl = H[11], gh = H[12], gl = H[13], hh = H[14], hl = H[15];
    for (t = 0; t < 80; t++) {
      var S1h = (eh >>> 14 | el << 18) ^ (eh >>> 18 | el << 14) ^ (el >>> 9 | eh << 23);
      var S1l = (el >>> 14 | eh << 18) ^ (el >>> 18 | eh << 14) ^ (eh >>> 9 | el << 23);
      var choiceH = (eh & fh) ^ (~eh & gh), choiceL = (el & fl) ^ (~el & gl);
      var t1l = (hl >>> 0) + (S1l >>> 0) + (choiceL >>> 0) + (SHA_K[2 * t + 1] >>> 0) + (Wl[t] >>> 0);
      var t1h = (hh + S1h + choiceH + SHA_K[2 * t] + Wh[t] + Math.floor(t1l / TWO32)) | 0;
      t1l = t1l | 0;
      var S0h = (ah >>> 28 | al << 4) ^ (al >>> 2 | ah << 30) ^ (al >>> 7 | ah << 25);
      var S0l = (al >>> 28 | ah << 4) ^ (ah >>> 2 | al << 30) ^ (ah >>> 7 | al << 25);
      var majH = (ah & bh) ^ (ah & ch) ^ (bh & ch), majL = (al & bl) ^ (al & cl) ^ (bl & cl);
      var t2l = (S0l >>> 0) + (majL >>> 0);
      var t2h = (S0h + majH + Math.floor(t2l / TWO32)) | 0;
      t2l = t2l | 0;
      hh = gh; hl = gl; gh = fh; gl = fl; fh = eh; fl = el;
      lo = (dl >>> 0) + (t1l >>> 0);
      eh = (dh + t1h + Math.floor(lo / TWO32)) | 0; el = lo | 0;
      dh = ch; dl = cl; ch = bh; cl = bl; bh = ah; bl = al;
      lo = (t1l >>> 0) + (t2l >>> 0);
      ah = (t1h + t2h + Math.floor(lo / TWO32)) | 0; al = lo | 0;
    }
    var state = [ah, al, bh, bl, ch, cl, dh, dl, eh, el, fh, fl, gh, gl, hh, hl];
    for (var k = 0; k < 16; k += 2) {
      lo = (H[k + 1] >>> 0) + (state[k + 1] >>> 0);
      H[k] = (H[k] + state[k] + Math.floor(lo / TWO32)) | 0;
      H[k + 1] = lo | 0;
    }
  }
  var out = new Uint8Array(64);
  for (var w = 0; w < 16; w++) {
    out[w * 4] = H[w] >>> 24 & 255; out[w * 4 + 1] = H[w] >>> 16 & 255; out[w * 4 + 2] = H[w] >>> 8 & 255; out[w * 4 + 3] = H[w] & 255;
  }
  return out;
}

// --- Ed25519 (RFC 8032), vérification seulement : s < L, clé décodée, encodage de [s]B - [k]A
// comparé octet pour octet à R, comme ring.
var P = (1n << 255n) - 19n;
var L = (1n << 252n) + 27742317777372353535851937790883648493n;
function md(a) { a %= P; return a < 0n ? a + P : a; }
function powmod(b, e) { var r = 1n; b = md(b); while (e > 0n) { if (e & 1n) r = r * b % P; b = b * b % P; e >>= 1n; } return r; }
function inv(a) { return powmod(a, P - 2n); }
var D = md(-121665n * inv(121666n));
var SQRT_M1 = powmod(2n, (P - 1n) / 4n);
function leInt(bytes) { var r = 0n; for (var k = bytes.length - 1; k >= 0; k--) r = (r << 8n) | BigInt(bytes[k]); return r; }
function recoverX(y, sign) {
  if (y >= P) return null;
  var y2 = y * y % P, u = md(y2 - 1n), v = md(D * y2 + 1n);
  var v3 = v * v % P * v % P, v7 = v3 * v3 % P * v % P;
  var x = u * v3 % P * powmod(u * v7 % P, (P - 5n) / 8n) % P;
  var vx2 = v * x % P * x % P;
  if (vx2 !== u) {
    if (vx2 !== md(-u)) return null;
    x = x * SQRT_M1 % P;
  }
  if (x === 0n && sign === 1) return null;
  if (Number(x & 1n) !== sign) x = P - x;
  return x;
}
function add(p, q) {
  var a = md((p[1] - p[0]) * (q[1] - q[0])), b = md((p[1] + p[0]) * (q[1] + q[0]));
  var c = md(2n * D * p[3] % P * q[3]), d = md(2n * p[2] * q[2]);
  var e = b - a, f = d - c, g = d + c, h = b + a;
  return [md(e * f), md(g * h), md(f * g), md(e * h)];
}
function scalarMul(s, p) {
  var q = [0n, 1n, 1n, 0n];
  while (s > 0n) { if (s & 1n) q = add(q, p); p = add(p, p); s >>= 1n; }
  return q;
}
function encodePoint(p) {
  var zi = inv(p[2]), x = md(p[0] * zi), y = md(p[1] * zi), out = new Uint8Array(32);
  for (var k = 0; k < 32; k++) { out[k] = Number(y & 255n); y >>= 8n; }
  out[31] |= Number(x & 1n) << 7;
  return out;
}
var BY = md(4n * inv(5n)), BX = recoverX(BY, 0), BASE = [BX, BY, 1n, md(BX * BY)];
function ed25519Verify(publicKey, message, signature) {
  if (publicKey.length !== 32 || signature.length !== 64) return false;
  var s = leInt(signature.subarray(32));
  if (s >= L) return false;
  var raw = new Uint8Array(publicKey);
  var sign = raw[31] >> 7;
  raw[31] &= 127;
  var ay = leInt(raw), ax = recoverX(ay, sign);
  if (ax === null) return false;
  var hashed = new Uint8Array(64 + message.length);
  hashed.set(signature.subarray(0, 32));
  hashed.set(publicKey, 32);
  hashed.set(message, 64);
  var k = leInt(sha512(hashed)) % L;
  var negA = [md(-ax), ay, 1n, md(-ax * ay)];
  var check = encodePoint(add(scalarMul(s, BASE), scalarMul(k, negA)));
  for (var i = 0; i < 32; i++) if (check[i] !== signature[i]) return false;
  return true;
}

// --- Le catalogue, au format de l'app (app_update::parse, catalog::signed_catalog).
function unsigned(lexeme, max) {
  if (!/^(0|[1-9][0-9]*)$/.test(lexeme)) return null;
  var n = BigInt(lexeme);
  return n <= max ? n : null;
}
function rustU64(text) {
  if (!/^\+?[0-9]+$/.test(text)) return null;
  var n = BigInt(text);
  return n <= U64_MAX ? n : null;
}
function numeric(version) {
  var parts = version.split('.');
  if (parts.length !== 3) return null;
  var out = [];
  for (var k = 0; k < 3; k++) { var n = rustU64(parts[k]); if (n === null) return null; out.push(n); }
  return out;
}
function catalogBuild(version, build) {
  if (!numeric(version)) return false;
  var plus = build.indexOf('+');
  if (plus < 0 || build.slice(0, plus) !== version) return false;
  return /^[0-9a-fA-F]{7}$/.test(build.slice(plus + 1));
}
function field(node, key, type) {
  var found = own(node.v, key);
  if (!found || found.t !== type) refuse('format');
  return found.v;
}
function entryOf(node) {
  if (node.t !== 'o') refuse('format');
  var entry = {
    version: field(node, 'version', 's'),
    build: field(node, 'build', 's'),
    target: field(node, 'target', 's'),
    size: unsigned(field(node, 'size', 'n'), U64_MAX),
    sha256: field(node, 'sha256', 's'),
    url: field(node, 'url', 's')
  };
  if (entry.size === null) refuse('format');
  var notes = own(node.v, 'notes');
  if (notes !== undefined) {
    if (notes.t !== 'a') refuse('format');
    for (var k = 0; k < notes.v.length; k++) if (notes.v[k].t !== 's') refuse('format');
  }
  var published = own(node.v, 'publishedAt');
  if (published !== undefined && published.t !== 's' && published.t !== 'z') refuse('format');
  return entry;
}
function compareVersions(a, b) {
  var x = numeric(a.version), y = numeric(b.version);
  for (var k = 0; k < 3; k++) { if (x[k] > y[k]) return -1; if (x[k] < y[k]) return 1; }
  return 0;
}
function pick(bytes) {
  if (bytes.length === 0 || bytes.length > ENVELOPE_LIMIT) refuse('envelope');
  var text = utf8Decode(bytes);
  if (text === null) refuse('envelope');
  var envelope = parseJson(text, 'envelope');
  if (envelope.t !== 'o') refuse('envelope');
  var catalog = own(envelope.v, 'catalog'), signature = own(envelope.v, 'signature');
  if (!catalog || catalog.t !== 's' || !signature || signature.t !== 's') refuse('envelope');
  var sig = hexToBytes(signature.v, 64);
  if (!sig) refuse('signature');
  var message = utf8Encode(catalog.v);
  if (!message) refuse('envelope');
  var signed = false;
  for (var k = 0; k < PUBLIC_KEYS.length && !signed; k++) {
    var key = hexToBytes(PUBLIC_KEYS[k], 32);
    signed = key !== null && ed25519Verify(key, message, sig);
  }
  if (!signed) refuse('signature');
  var root = parseJson(catalog.v, 'format');
  if (root.t !== 'o') refuse('format');
  var schema = unsigned(field(root, 'schema', 'n'), U32_MAX);
  var product = field(root, 'product', 's');
  var entries = field(root, 'releases', 'a').map(entryOf);
  if (schema === null || schema !== 1n || product !== PRODUCT) refuse('format');
  var forTarget = entries.filter(function (e) { return e.target === TARGET; });
  var found = forTarget.filter(function (e) {
    return catalogBuild(e.version, e.build) && e.size > 0n && e.size <= ARCHIVE_LIMIT &&
      hexToBytes(e.sha256, 32) !== null && e.url.indexOf(RELEASES) === 0;
  });
  if (forTarget.length > 0 && found.length === 0) refuse('invalid-entries');
  if (found.length === 0) return 'empty';
  found.sort(compareVersions);
  var best = found[0];
  var strict = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$/;
  if (!strict.test(best.version) || !/^[0-9a-f]{7}$/.test(best.build.slice(best.version.length + 1)) ||
      best.url !== RELEASES + 'v' + best.version + '/inser-' + TARGET + '.tar.gz') refuse('doubtful');
  return ['ok', 'version=' + best.version, 'build=' + best.build, 'size=' + best.size.toString(),
    'sha256=' + best.sha256.toLowerCase(), 'url=' + best.url].join('\n');
}

// osascript -l JavaScript verify.js <enveloppe en hexadécimal> : la réponse sur la sortie standard.
function run(argv) {
  try {
    if (!argv || argv.length !== 1) refuse('usage');
    var bytes = hexToBytes(String(argv[0]));
    if (!bytes) refuse('envelope');
    return pick(bytes);
  } catch (error) {
    return 'refused\n' + (error instanceof Refusal ? error.code : 'internal');
  }
}
INSER_VERIFIER
}

# --- Contrôles de signature ---------------------------------------------------------------------

# La sortie de `codesign -dvvv` : ad hoc, identifiant, autorités, équipe, horodatage, runtime.
read_signature() {
    sig_adhoc=0 sig_identifier= sig_team= sig_leaf= sig_second= sig_last= sig_timestamp=0 sig_runtime=0
    sig_count=0
    while IFS= read -r sig_line; do
        case $sig_line in
            Signature=adhoc) sig_adhoc=1 ;;
            Identifier=*) [ -n "$sig_identifier" ] || sig_identifier=${sig_line#Identifier=} ;;
            Authority=*)
                sig_count=$((sig_count + 1))
                sig_value=${sig_line#Authority=}
                [ "$sig_count" = 1 ] && sig_leaf=$sig_value
                [ "$sig_count" = 2 ] && sig_second=$sig_value
                sig_last=$sig_value
                ;;
            TeamIdentifier=*) sig_team=${sig_line#TeamIdentifier=} ;;
            Timestamp=*) sig_timestamp=1 ;;
            'CodeDirectory '*)
                case $sig_line in *'flags=0x'*'('*runtime*')'*) sig_runtime=1 ;; esac
                ;;
        esac
    done <"$1"
    sig_leaf_team=
    case $sig_leaf in
        'Developer ID Application: '*' ('*')')
            sig_leaf_team=${sig_leaf##*(}
            sig_leaf_team=${sig_leaf_team%)}
            is_team "$sig_leaf_team" || sig_leaf_team=
            ;;
    esac
}

# codesign --verify --deep --strict, et l'exigence Developer ID de l'équipe $2 pour dev.inser.app.
verify_requirement() {
    "$CODESIGN" --verify --deep --strict \
        --test-requirement="=anchor apple generic and identifier \"$BUNDLE_ID\" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$2\"" \
        "$1" </dev/null >/dev/null 2>"$tmp/requirement.err"
}

# Le bundle $1 est signé Developer ID Application (équipe $2 si donnée), notarisé : sinon refus.
require_developer_id() {
    dev_app=$1 dev_expected=$2
    "$CODESIGN" -dvvv "$dev_app" </dev/null >/dev/null 2>"$tmp/codesign.txt" ||
        fail "could not read the signature of the downloaded Inser: $(first_line "$tmp/codesign.txt")" \
            "signature de l'Inser téléchargé illisible : $(first_line "$tmp/codesign.txt")"
    read_signature "$tmp/codesign.txt"
    [ "$sig_adhoc" = 0 ] ||
        fail "the downloaded Inser is signed ad hoc; Developer ID Application expected." \
            "l'Inser téléchargé est signé ad hoc ; Developer ID Application attendu."
    [ "$sig_identifier" = "$BUNDLE_ID" ] ||
        fail "the downloaded app is signed as ${sig_identifier:-unknown}, not $BUNDLE_ID." \
            "l'app téléchargée est signée ${sig_identifier:-sans identifiant}, pas $BUNDLE_ID."
    [ -n "$sig_leaf_team" ] ||
        fail "the downloaded Inser is not signed with a Developer ID Application certificate (${sig_leaf:-no authority})." \
            "l'Inser téléchargé n'est pas signé par un certificat Developer ID Application (${sig_leaf:-aucune autorité})."
    if [ "$sig_second" != 'Developer ID Certification Authority' ] || [ "$sig_last" != 'Apple Root CA' ]; then
        fail "unexpected certificate chain for the downloaded Inser." "chaîne de certificats inattendue pour l'Inser téléchargé."
    fi
    [ "$sig_team" = "$sig_leaf_team" ] ||
        fail "team ${sig_team:-missing} does not match the certificate ($sig_leaf_team)." \
            "équipe ${sig_team:-absente} différente de celle du certificat ($sig_leaf_team)."
    if [ -n "$dev_expected" ] && [ "$sig_leaf_team" != "$dev_expected" ]; then
        fail "the downloaded Inser is signed by team $sig_leaf_team, the installed one by $dev_expected: nothing was replaced." \
            "l'Inser téléchargé est signé par l'équipe $sig_leaf_team, celui installé par $dev_expected : rien n'a été remplacé."
    fi
    [ "$sig_timestamp" = 1 ] || fail "the signature has no secure timestamp." "la signature n'a pas d'horodatage sécurisé."
    [ "$sig_runtime" = 1 ] || fail "the signature lacks the hardened runtime." "la signature n'a pas le runtime renforcé."
    verify_requirement "$dev_app" "$sig_leaf_team" ||
        fail "the signature of the downloaded Inser does not verify: $(first_line "$tmp/requirement.err")" \
            "la signature de l'Inser téléchargé ne se vérifie pas : $(first_line "$tmp/requirement.err")"
    "$SPCTL" --assess --type execute -vvvv "$dev_app" </dev/null >"$tmp/spctl.txt" 2>&1 ||
        fail "macOS rejected the downloaded Inser: $(first_line "$tmp/spctl.txt")" \
            "macOS a refusé l'Inser téléchargé : $(first_line "$tmp/spctl.txt")"
    gk_accepted=0 gk_source= gk_origin=
    while IFS= read -r gk_line; do
        case $gk_line in
            *': accepted') gk_accepted=1 ;;
            source=*) gk_source=${gk_line#source=} ;;
            origin=*) gk_origin=${gk_line#origin=} ;;
        esac
    done <"$tmp/spctl.txt"
    gk_team=
    case $gk_origin in
        'Developer ID Application: '*' ('*')')
            gk_team=${gk_origin##*(}
            gk_team=${gk_team%)}
            ;;
    esac
    if [ "$gk_accepted" != 1 ] || [ "$gk_source" != 'Notarized Developer ID' ] ||
        [ "$gk_team" != "$sig_leaf_team" ]; then
        fail "Gatekeeper did not accept a notarized Developer ID Inser (source: ${gk_source:-unknown})." \
            "Gatekeeper n'a pas accepté un Inser Developer ID notarisé (source : ${gk_source:-inconnue})."
    fi
    dev_team=$sig_leaf_team
}

# L'Inser installé est intact et signé Developer ID (pour dire « déjà à jour »).
installed_trusted() {
    "$CODESIGN" -dvvv "$1" </dev/null >/dev/null 2>"$tmp/installed.txt" || return 1
    read_signature "$tmp/installed.txt"
    [ "$sig_adhoc" = 0 ] && [ -n "$sig_leaf_team" ] && [ "$sig_team" = "$sig_leaf_team" ] || return 1
    verify_requirement "$1" "$sig_leaf_team"
}

# La cible $target est déjà à la version et à la build du catalogue, intacte et signée Developer
# ID : rien à remplacer.
target_current() {
    [ "$1" = "$version" ] && grep -F -q -a -e "$build" "$target/Contents/MacOS/inser" 2>/dev/null &&
        installed_trusted "$target"
}

say_current() {
    say "Inser $version ($build) is already up to date in $target ($chan channel)." \
        "Inser $version ($build) est déjà à jour dans $target (canal $chan)."
}

# La version installée $1 face à celle du catalogue : plus récente, elle est gardée (sortie) ;
# incomparable, refus.
keep_if_newer() {
    case "$1" in
        0.0.[1-9]|0.0.[1-9][0-9]|0.0.[1-9][0-9][0-9])
            fail "Inser $1 in $target is a local build. Move it before installing a public release." \
                "Inser $1 dans $target est une version locale. Déplacez-la avant d'installer une version publique."
            ;;
    esac
    version_gt "$1" "$version"
    case $? in
        0)
            say "Inser $1 installed in $target is newer than $version ($chan channel): it is kept." \
                "Inser $1 installé dans $target est plus récent que $version (canal $chan) : il est gardé."
            exit 0
            ;;
        2)
            fail "cannot compare the installed version (${1:-unknown}) with $version; nothing was replaced." \
                "impossible de comparer la version installée (${1:-inconnue}) à $version : rien n'a été remplacé."
            ;;
    esac
}

# Identifiant, version, exécutable et build du bundle $1 : ceux du catalogue, sinon refus.
check_identity() {
    plist="$1/Contents/Info.plist"
    [ -d "$1" ] && [ ! -L "$1" ] && [ -f "$plist" ] && [ ! -L "$plist" ] ||
        fail "incomplete bundle: $plist missing." "bundle incomplet : $plist absent."
    found=$(plist_get "$plist" CFBundleIdentifier)
    [ "$found" = "$BUNDLE_ID" ] ||
        fail "the archive contains ${found:-an unknown app}, not $BUNDLE_ID." "l'archive contient ${found:-une app inconnue}, pas $BUNDLE_ID."
    found=$(plist_get "$plist" CFBundleShortVersionString)
    [ "$found" = "$version" ] ||
        fail "the archive contains version ${found:-unknown}, the catalog announces $version." \
            "l'archive contient la version ${found:-inconnue}, le catalogue annonce $version."
    found=$(plist_get "$plist" CFBundleExecutable)
    exe="$1/Contents/MacOS/inser"
    if [ "$found" != inser ] || [ -L "$exe" ] || [ ! -f "$exe" ] || [ ! -x "$exe" ]; then
        fail "incomplete bundle: Contents/MacOS/inser missing or not executable." \
            "bundle incomplet : Contents/MacOS/inser absent ou non exécutable."
    fi
    grep -F -q -a -e "$build" "$exe" 2>/dev/null ||
        fail "the archive's executable is not build $build." "l'exécutable de l'archive n'est pas la build $build."
}

# --- Étapes -------------------------------------------------------------------------------------

parse_args() {
    channel=stable launch=1
    while [ $# -gt 0 ]; do
        case $1 in
            --channel)
                [ $# -ge 2 ] || usage_error "$1"
                channel=$2
                shift 2
                ;;
            --channel=*)
                channel=${1#--channel=}
                shift
                ;;
            --no-launch)
                launch=0
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) usage_error "$1" ;;
        esac
    done
    case $channel in
        stable | Stable) channel=stable ;;
        latest | Latest) channel=latest ;;
        *) usage_error "--channel $channel" ;;
    esac
    channel_label
}

check_platform() {
    os=$("$UNAME" -s 2>/dev/null </dev/null)
    [ "$os" = Darwin ] ||
        fail "Inser is published for macOS only (this system: ${os:-unknown})." \
            "Inser n'est publié que pour macOS (ce système : ${os:-inconnu})."
    arch=$("$UNAME" -m 2>/dev/null </dev/null)
    if [ "$arch" != arm64 ]; then
        # Un terminal sous Rosetta dit x86_64 sur un Mac à puce Apple.
        [ "$("$SYSCTL" -in hw.optional.arm64 2>/dev/null </dev/null)" = 1 ] ||
            fail "Inser requires a Mac with Apple silicon (this Mac: ${arch:-unknown})." \
                "Inser demande un Mac à puce Apple (ce Mac : ${arch:-inconnu})."
    fi
    [ "$("$ID" -u 2>/dev/null </dev/null)" != 0 ] ||
        fail "do not run the installer as root or with sudo." "ne lancez pas l'installation en root ni avec sudo."
    if [ -z "${HOME:-}" ] || [ ! -d "$HOME" ]; then
        fail "HOME is not set to an existing folder." "HOME ne désigne pas un dossier existant."
    fi
}

# Inser ouvert, ou un remplacement de sa mise à jour automatique en cours : refus.
ensure_not_running() {
    "$PS" -axww -o command= </dev/null >"$tmp/ps.txt" 2>/dev/null && [ -s "$tmp/ps.txt" ] ||
        fail "could not list processes to make sure Inser is closed." \
            "impossible de lister les processus pour s'assurer qu'Inser est fermé."
    while IFS= read -r ps_line; do
        case $ps_line in
            *[Ii]nser.app/Contents/MacOS/inser | *[Ii]'nser.app/Contents/MacOS/inser '*)
                fail "Inser is running; quit it, then run the installer again." \
                    "Inser est ouvert ; quittez-le, puis relancez l'installation."
                ;;
            *app-update/swap.sh*)
                fail "an Inser update is being applied; run the installer again once it is done." \
                    "une mise à jour d'Inser est en cours ; relancez l'installation une fois terminée."
                ;;
        esac
    done <"$tmp/ps.txt"
    for ps_dir in "$SYSTEM_APPS" "$HOME/Applications"; do
        for ps_swap in "$ps_dir"/[Ii]nser.app.swap.*; do
            if exists "$ps_swap"; then
                fail "an Inser update did not finish ($ps_swap); open Inser once so it settles it, then run again." \
                    "une mise à jour d'Inser n'est pas terminée ($ps_swap) : ouvrez Inser une fois pour qu'il la règle, puis relancez."
            fi
        done
    done
}

write_journal() {
    printf '%s\n' "$1" >"$work/journal.part" && mv -f "$work/journal.part" "$work/journal" ||
        fail "could not write $work/journal." "écriture impossible : $work/journal."
}

# Le dossier de travail $2 laissé dans $1 par une installation arrêtée : l'ancienne app revient si
# elle avait quitté sa place, puis le dossier est retiré. Rien n'est deviné : sinon refus.
recover_work() {
    rec_dir=$1 rec_work=$2
    if [ -L "$rec_work" ] || [ ! -d "$rec_work" ] || [ ! -O "$rec_work" ]; then
        fail "$rec_work was not left by this installer for your account; inspect it, then remove it." \
            "$rec_work n'a pas été laissé par cette installation pour votre compte : examinez-le, puis retirez-le."
    fi
    rec_owner=$(first_line "$rec_work/owner")
    case $rec_owner in
        '' | *[!0-9]*) ;;
        *)
            if kill -0 "$rec_owner" 2>/dev/null; then
                fail "another installation is running (process $rec_owner, $rec_work); run again once it ends." \
                    "une autre installation est en cours (processus $rec_owner, $rec_work) ; relancez une fois terminée."
            fi
            ;;
    esac
    rec_journal=$(first_line "$rec_work/journal")
    find_bundle "$rec_work/previous"
    rec_previous=$found_bundle
    case $rec_journal in
        '' | stage)
            if [ -n "$rec_previous" ]; then
                fail "$rec_work holds an Inser in an unexpected state; inspect it before running again." \
                    "$rec_work contient un Inser dans un état inattendu : examinez-le avant de relancer."
            fi
            ;;
        commit) ;;
        swap)
            if [ -n "$rec_previous" ]; then
                ensure_not_running
                rec_target="$rec_dir/${rec_previous##*/}"
                find_bundle "$rec_dir"
                if [ -n "$found_bundle" ] && [ "$found_bundle" != "$rec_target" ]; then
                    fail "$found_bundle appeared during the installation; the previous Inser is in $rec_previous." \
                        "$found_bundle est apparu pendant l'installation. L'ancien Inser est dans $rec_previous."
                fi
                if exists "$rec_target"; then
                    if exists "$rec_work/failed" || ! mv "$rec_target" "$rec_work/failed"; then
                        fail "could not undo the interrupted installation; the previous Inser is in $rec_previous." \
                            "impossible de défaire l'installation interrompue : l'ancien Inser est dans $rec_previous."
                    fi
                fi
                mv "$rec_previous" "$rec_target" ||
                    fail "could not undo the interrupted installation; the previous Inser is in $rec_previous." \
                        "impossible de défaire l'installation interrompue : l'ancien Inser est dans $rec_previous."
                warn "An interrupted installation was undone: the previous Inser is back in $rec_target." \
                    "Une installation interrompue a été défaite : l'ancien Inser est revenu dans $rec_target."
            fi
            ;;
        *)
            fail "$rec_work has an unknown journal; inspect it before running again." \
                "$rec_work a un journal inconnu : examinez-le avant de relancer."
            ;;
    esac
    rm -rf "$rec_work" ||
        fail "could not remove $rec_work." "impossible de retirer $rec_work."
}

recover_leftovers() {
    for rec_candidate in "$SYSTEM_APPS" "$HOME/Applications"; do
        if exists "$rec_candidate/.inser-install"; then
            recover_work "$rec_candidate" "$rec_candidate/.inser-install"
        fi
    done
}

# Le dossier de travail privé dans $1 (sur le volume de la cible : les renommages y sont
# atomiques). Il sert aussi de verrou : une seule installation à la fois.
take_work() {
    take_dir="$1/.inser-install"
    if ! mkdir -m 700 "$take_dir" 2>/dev/null; then
        exists "$take_dir" || return 1
        recover_work "$1" "$take_dir"
        mkdir -m 700 "$take_dir" 2>/dev/null || return 1
    fi
    work=$take_dir
    printf '%s\n' "$$" >"$work/owner" || fail "could not write $work/owner." "écriture impossible : $work/owner."
    write_journal stage
    phase=stage
}

read_catalog() {
    if [ "$channel" = latest ]; then cat_file=inser-catalog-latest.json; else cat_file=inser-catalog.json; fi
    envelope="$tmp/catalog.json"
    cat_code=$("$CURL" -q --proto =https --proto-redir =https --tlsv1.2 -sS -L --max-time 25 \
        --max-filesize "$ENVELOPE_LIMIT" -H 'Cache-Control: no-cache' \
        -o "$envelope" -w '%{http_code}' "$RELEASES$cat_file" </dev/null 2>"$tmp/curl.err")
    cat_status=$?
    if [ "$cat_status" = 0 ] && [ "$cat_code" = 200 ]; then
        :
    elif [ "$cat_status" = 0 ] && [ "$cat_code" = 404 ]; then
        fail "the $chan channel has no published catalog: nothing to install." \
            "le canal $chan n'a aucun catalogue publié : rien à installer."
    else
        fail "could not read the catalog (HTTP ${cat_code:-000}, curl $cat_status)." \
            "catalogue illisible (HTTP ${cat_code:-000}, curl $cat_status)."
    fi
    env_size=$(stat -f %z "$envelope" 2>/dev/null)
    case $env_size in '' | *[!0-9]*) env_size=0 ;; esac
    if [ "$env_size" -le 0 ] || [ "$env_size" -gt "$ENVELOPE_LIMIT" ]; then
        fail "unreadable or oversized catalog." "catalogue illisible ou trop grand."
    fi
    env_hex=$(od -An -v -tx1 "$envelope" | tr -d ' \n')
    case $env_hex in *[!0-9a-f]*) env_hex= ;; esac
    [ "${#env_hex}" -eq $((env_size * 2)) ] || fail "unreadable catalog." "catalogue illisible."
    write_verifier "$tmp/verify.js" || fail "could not write $tmp/verify.js." "écriture impossible : $tmp/verify.js."
    verdict=$("$OSASCRIPT" -l JavaScript "$tmp/verify.js" "$env_hex" </dev/null 2>"$tmp/verify.err") ||
        fail "could not run the catalog check (osascript): $(first_line "$tmp/verify.err")" \
            "la vérification du catalogue n'a pas pu tourner (osascript) : $(first_line "$tmp/verify.err")"
    v_state= version= build= size= sha= url= v_reason= v_count=0
    while IFS= read -r v_line; do
        v_count=$((v_count + 1))
        if [ "$v_count" = 1 ]; then
            v_state=$v_line
            continue
        fi
        case $v_line in
            version=*) version=${v_line#version=} ;;
            build=*) build=${v_line#build=} ;;
            size=*) size=${v_line#size=} ;;
            sha256=*) sha=${v_line#sha256=} ;;
            url=*) url=${v_line#url=} ;;
            *) v_reason=$v_line ;;
        esac
    done <<EOF
$verdict
EOF
    case $v_state in
        ok) ;;
        empty)
            fail "the $chan channel has no release for this Mac ($TARGET): nothing to install." \
                "le canal $chan n'a aucune version pour ce Mac ($TARGET) : rien à installer."
            ;;
        refused)
            case $v_reason in
                signature)
                    fail "invalid catalog signature: nothing was installed." \
                        "signature du catalogue invalide : rien n'a été installé."
                    ;;
                invalid-entries)
                    fail "the catalog has no valid entry for $TARGET: nothing was installed." \
                        "le catalogue n'a aucune entrée valide pour $TARGET : rien n'a été installé."
                    ;;
                doubtful)
                    fail "the catalog's latest entry has an unexpected version or address: nothing was installed." \
                        "la dernière entrée du catalogue a une version ou une adresse inattendue : rien n'a été installé."
                    ;;
                *)
                    fail "unreadable or unsupported catalog ($v_reason): nothing was installed." \
                        "catalogue illisible ou non pris en charge ($v_reason) : rien n'a été installé."
                    ;;
            esac
            ;;
        *) fail "unexpected answer from the catalog check." "réponse inattendue de la vérification du catalogue." ;;
    esac
    # Défense en profondeur : chaque valeur reprise est revérifiée ici.
    v_rev=${build#*+}
    v_ok=1
    split_version "$version" || v_ok=0
    [ "${build%%+*}" = "$version" ] || v_ok=0
    case $v_rev in [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;; *) v_ok=0 ;; esac
    case $size in '' | *[!0-9]* | 0* | ??????????*) v_ok=0 ;; esac
    [ "$v_ok" = 1 ] && [ "$size" -le "$ARCHIVE_LIMIT" ] || v_ok=0
    case $sha in *[!0-9a-f]*) v_ok=0 ;; esac
    [ "${#sha}" -eq 64 ] || v_ok=0
    [ "$url" = "${RELEASES}v$version/inser-$TARGET.tar.gz" ] || v_ok=0
    [ "$v_ok" = 1 ] || fail "unexpected answer from the catalog check." "réponse inattendue de la vérification du catalogue."
}

# La cible : l'Inser déjà installé (un seul), sinon rien encore (choisie à l'installation).
locate_target() {
    user_dir="$HOME/Applications"
    find_bundle "$SYSTEM_APPS"
    sys_app=$found_bundle
    find_bundle "$user_dir"
    user_app=$found_bundle
    dest= target= old_version= old_team=
    if [ -n "$sys_app" ] && [ -n "$user_app" ]; then
        fail "Inser is installed in both $SYSTEM_APPS and $user_dir; keep only one, then run again." \
            "Inser est installé dans $SYSTEM_APPS et dans $user_dir : n'en gardez qu'un, puis relancez."
    fi
    if [ -n "$sys_app" ]; then
        dest=$SYSTEM_APPS
        target=$sys_app
    elif [ -n "$user_app" ]; then
        [ ! -L "$user_dir" ] ||
            fail "$user_dir is a symbolic link; nothing was installed." "$user_dir est un lien symbolique : rien n'a été installé."
        dest=$user_dir
        target=$user_app
    else
        return 0
    fi
    [ ! -L "$target" ] ||
        fail "$target is a symbolic link; it is left untouched." "$target est un lien symbolique : il reste tel quel."
    [ -d "$target" ] ||
        fail "$target is not an application; it is left untouched." "$target n'est pas une application : il reste tel quel."
    old_id=$(plist_get "$target/Contents/Info.plist" CFBundleIdentifier)
    [ "$old_id" = "$BUNDLE_ID" ] ||
        fail "another application is installed as $target (${old_id:-unknown identifier}); it is left untouched." \
            "une autre application est installée sous $target (${old_id:-identifiant inconnu}) : elle reste telle quelle."
    old_version=$(plist_get "$target/Contents/Info.plist" CFBundleShortVersionString)
    if "$CODESIGN" -dvvv "$target" </dev/null >/dev/null 2>"$tmp/old.txt"; then
        read_signature "$tmp/old.txt"
        if [ "$sig_adhoc" = 0 ] && [ -n "$sig_leaf_team" ] && [ "$sig_team" = "$sig_leaf_team" ]; then
            old_team=$sig_leaf_team
        fi
    fi
}

download_and_verify() {
    archive="$tmp/inser.tar.gz"
    if [ -t 2 ]; then dl_progress=-#; else dl_progress=-sS; fi
    say "Downloading Inser $version ($chan channel)..." "Téléchargement d'Inser $version (canal $chan)…"
    "$CURL" -q --proto =https --proto-redir =https --tlsv1.2 -f -L "$dl_progress" --connect-timeout 20 \
        --speed-limit 1024 --speed-time 60 --max-filesize "$size" -o "$archive" "$url" </dev/null ||
        fail "could not download $url." "téléchargement impossible : $url."
    dl_size=$(stat -f %z "$archive" 2>/dev/null)
    dl_digest=$(openssl dgst -sha256 <"$archive" 2>/dev/null)
    dl_digest=${dl_digest##* }
    if [ "$dl_size" != "$size" ] || [ "$dl_digest" != "$sha" ]; then
        fail "the downloaded archive does not match the signed catalog: nothing was installed." \
            "l'archive téléchargée ne correspond pas au catalogue signé : rien n'a été installé."
    fi
    # Les noms, avant d'extraire quoi que ce soit.
    tar -t -z -f "$archive" </dev/null >"$tmp/list.txt" 2>"$tmp/tar.err" ||
        fail "unreadable archive: $(first_line "$tmp/tar.err")" "archive illisible : $(first_line "$tmp/tar.err")"
    list_count=0
    while IFS= read -r list_name; do
        list_count=$((list_count + 1))
        [ "$list_count" -le "$ENTRY_LIMIT" ] || fail "too many entries in the archive." "trop d'entrées dans l'archive."
        list_name=${list_name#./}
        list_name=${list_name%/}
        [ -n "$list_name" ] && [ "$list_name" != . ] || continue
        case $list_name in
            inser.app | inser.app/*) ;;
            *) fail "unexpected entry in the archive: $list_name" "entrée inattendue dans l'archive : $list_name" ;;
        esac
        case "/$list_name/" in
            */../* | */./* | *//* | */._* | *\\* | *:*)
                fail "entry rejected in the archive: $list_name" "entrée refusée dans l'archive : $list_name"
                ;;
        esac
    done <"$tmp/list.txt"
    [ "$list_count" -gt 0 ] || fail "empty archive." "archive vide."
    unpacked=$(gzip -dc <"$archive" 2>/dev/null | head -c $((UNPACKED_LIMIT + 1)) | wc -c | tr -d ' ')
    case $unpacked in '' | *[!0-9]*) unpacked=$((UNPACKED_LIMIT + 1)) ;; esac
    [ "$unpacked" -le "$UNPACKED_LIMIT" ] ||
        fail "the archive unpacks to more than 2 GiB." "l'archive décompressée dépasse 2 Gio."
    extracted="$tmp/x"
    mkdir -m 700 "$extracted" || fail "could not create $extracted." "création impossible : $extracted."
    tar -x -z -f "$archive" -C "$extracted" --no-same-owner --no-xattrs --no-mac-metadata --no-acls --no-fflags \
        </dev/null 2>"$tmp/tar.err" ||
        fail "could not extract the archive: $(first_line "$tmp/tar.err")" \
            "extraction impossible : $(first_line "$tmp/tar.err")"
    [ "$(cd "$extracted" && ls -A)" = inser.app ] ||
        fail "the archive must contain inser.app only." "l'archive ne doit contenir que inser.app."
    newline='
'
    odd=$(find "$extracted" \( ! -type f ! -type d \) -o \( -type f -links +1 \) -o -perm -4000 -o -perm -2000 \
        -o -perm -0002 -o -name "*$newline*" 2>&1 | head -n 1)
    [ -z "$odd" ] ||
        fail "the archive contains a link, a special file or unsafe permissions." \
            "l'archive contient un lien, un fichier spécial ou des droits dangereux."
    new="$extracted/inser.app"
    check_identity "$new"
    require_developer_id "$new" "$old_team"
}

# Le remplacement : copie à côté de la cible, ancienne app mise à l'écart, nouvelle app en place,
# vérifiée, puis seulement l'ancienne retirée. Un échec ou une interruption la remet en place.
install_bundle() {
    if [ -z "$dest" ]; then
        if take_work "$SYSTEM_APPS"; then
            dest=$SYSTEM_APPS
        else
            [ ! -L "$user_dir" ] ||
                fail "$user_dir is a symbolic link; nothing was installed." "$user_dir est un lien symbolique : rien n'a été installé."
            if [ ! -d "$user_dir" ]; then
                mkdir -m 755 "$user_dir" ||
                    fail "could not create $user_dir." "création impossible : $user_dir."
            fi
            take_work "$user_dir" ||
                fail "neither $SYSTEM_APPS nor $user_dir is writable; nothing was installed." \
                    "ni $SYSTEM_APPS ni $user_dir n'est inscriptible : rien n'a été installé."
            dest=$user_dir
        fi
        target="$dest/Inser.app"
    else
        take_work "$dest" ||
            fail "$dest is not writable: the Inser installed there cannot be replaced." \
                "$dest n'est pas inscriptible : l'Inser qui s'y trouve ne peut pas être remplacé."
    fi
    staged="$work/new/inser.app"
    mkdir "$work/new" && ditto --noextattr --noacl "$new" "$staged" </dev/null 2>"$tmp/ditto.err" ||
        fail "could not copy Inser to $dest: $(first_line "$tmp/ditto.err")" \
            "copie impossible dans $dest : $(first_line "$tmp/ditto.err")"
    check_identity "$staged"
    verify_requirement "$staged" "$dev_team" ||
        fail "the copy in $dest does not verify: $(first_line "$tmp/requirement.err")" \
            "la copie dans $dest ne se vérifie pas : $(first_line "$tmp/requirement.err")"
    ensure_not_running
    # Une installation concurrente peut avoir créé l'autre variante du nom.
    find_bundle "$SYSTEM_APPS"
    locked_system=$found_bundle
    find_bundle "$user_dir"
    if [ "$sys_app" != "$locked_system" ] || [ "$user_app" != "$found_bundle" ]; then
        fail "$target changed during the installation; run again." "$target a changé pendant l'installation ; relancez."
    fi
    had_old=0
    if exists "$target"; then
        [ -n "$old_version" ] && [ ! -L "$target" ] &&
            [ "$(plist_get "$target/Contents/Info.plist" CFBundleIdentifier)" = "$BUNDLE_ID" ] ||
            fail "$target changed during the installation; run again." "$target a changé pendant l'installation ; relancez."
        # Relue sous le verrou : une autre installation (Dernière, par exemple) a pu se terminer
        # pendant le téléchargement. Une version plus récente ou la même build ne sont jamais
        # remplacées ; toute autre version que celle lue au départ arrête l'installation.
        lock_version=$(plist_get "$target/Contents/Info.plist" CFBundleShortVersionString)
        keep_if_newer "$lock_version"
        if target_current "$lock_version"; then
            say_current
            exit 0
        fi
        [ "$lock_version" = "$old_version" ] ||
            fail "$target changed during the installation; run again." "$target a changé pendant l'installation ; relancez."
        had_old=1
    elif [ -n "$old_version" ]; then
        fail "$target disappeared during the installation; run again." "$target a disparu pendant l'installation ; relancez."
    fi
    mkdir "$work/previous" || fail "could not create $work/previous." "création impossible : $work/previous."
    previous="$work/previous/${target##*/}"
    write_journal swap
    phase=swap
    if [ "$had_old" = 1 ]; then
        mv "$target" "$previous" ||
            fail "could not move the installed Inser aside." "impossible de mettre l'Inser installé de côté."
    fi
    mv "$staged" "$target" || fail "could not put Inser in $target." "impossible de mettre Inser dans $target."
    check_identity "$target"
    verify_requirement "$target" "$dev_team" ||
        fail "the installed copy does not verify: $(first_line "$tmp/requirement.err")" \
            "la copie installée ne se vérifie pas : $(first_line "$tmp/requirement.err")"
    write_journal commit
    phase=commit
    rm -rf "$work" || warn "could not remove $work." "impossible de retirer $work."
    work=
    phase=done
}

# L'installation n'a pas abouti alors que les bundles bougeaient : l'ancien revient.
undo_swap() {
    if [ "$had_old" = 1 ]; then
        if exists "$previous"; then
            if exists "$target" && ! mv "$target" "$work/failed" 2>/dev/null; then
                warn "could not undo the installation; the previous Inser is in $previous." \
                    "impossible de défaire l'installation : l'ancien Inser est dans $previous."
                phase=kept
                return
            fi
            if ! mv "$previous" "$target" 2>/dev/null; then
                warn "could not undo the installation; the previous Inser is in $previous." \
                    "impossible de défaire l'installation : l'ancien Inser est dans $previous."
                phase=kept
                return
            fi
            warn "The previous Inser was restored in $target." "L'ancien Inser a été remis dans $target."
        fi
    elif exists "$target" && ! mv "$target" "$work/failed" 2>/dev/null; then
        phase=kept
        return
    fi
    phase=undone
}

on_exit() {
    exit_status=$?
    trap '' INT TERM HUP
    [ "$phase" = swap ] && undo_swap
    if [ -n "$work" ] && [ "$phase" != kept ]; then rm -rf "$work"; fi
    if [ -n "$tmp" ]; then rm -rf "$tmp"; fi
    exit "$exit_status"
}

main() {
    case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in fr*) lang_fr=1 ;; esac
    PATH='/usr/bin:/bin:/usr/sbin:/sbin'
    export PATH
    LC_ALL=C
    export LC_ALL
    unset GZIP TAR_READER_OPTIONS TAR_WRITER_OPTIONS CDPATH
    umask 022
    set -u
    tmp= work= phase=none had_old=0 dest= target= old_version= user_dir="${HOME:-}/Applications" dev_team= chan=Stable
    trap on_exit EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP

    parse_args "$@"
    check_platform
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/inser-install.XXXXXXXX") ||
        fail "could not create a temporary folder." "création impossible d'un dossier temporaire."
    if [ ! -d "$tmp" ] || [ -L "$tmp" ] || [ ! -O "$tmp" ]; then
        fail "unsafe temporary folder: $tmp" "dossier temporaire douteux : $tmp"
    fi
    recover_leftovers
    read_catalog
    locate_target
    if [ -n "$target" ]; then
        if target_current "$old_version"; then
            say_current
            exit 0
        fi
        keep_if_newer "$old_version"
    fi
    ensure_not_running
    download_and_verify
    install_bundle
    say "Inser $version ($build) installed in $target from the signed catalog ($chan channel)." \
        "Inser $version ($build) installé dans $target depuis le catalogue signé (canal $chan)."
    if [ "$channel" = latest ]; then
        say "Inser then follows its own update channel (Stable by default): choose Latest under Update channel in its settings to stay on Latest." \
            "Inser suit ensuite son propre canal (Stable par défaut) : choisissez Dernière dans Canal des mises à jour de ses réglages pour y rester."
    fi
    if [ "$launch" = 1 ]; then
        "$OPEN" "$target" </dev/null >/dev/null 2>&1 ||
            warn "Inser is installed but could not be opened: open $target yourself." \
                "Inser est installé mais n'a pas pu s'ouvrir : ouvrez $target vous-même."
    fi
    exit 0
}

main "$@"
