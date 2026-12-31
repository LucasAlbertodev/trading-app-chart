// What lib/proxy.mjs makes of typed proxy addresses; the Rust port must agree.
// Run: node src-tauri/tests/fixtures/make-proxy-golden.mjs
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseProxyServer, normalizeProxySettings } from '../../../lib/proxy.mjs';

const typed = ['127.0.0.1:7890', ' 127.0.0.1:7890 ', 'localhost:8080', 'http://localhost:8080/', 'https://p.example.com:443', 'http://p.example.com:80', 'proxy.example.com:80',
  'socks5://127.0.0.1:1080', 'SOCKS5://127.0.0.1:1080', 'socks://127.0.0.1:1080', 'socks5h://h.example:1080', 'http://[::1]:3128', 'http://me:secret@proxy.example.com:8080',
  'me@proxy.example.com:8080', 'user:p%40ss@10.0.0.1:3128', '', '   ', 'ftp://x:1', 'HTTPS://X.COM:9', '127.0.0.1', '127.0.0.1:0', '127.0.0.1:65535', '127.0.0.1:65536', '127.0.0.1:70000',
  '127.0.0.1:80/path', '127.0.0.1:80/?q=1', '127.0.0.1:80#frag', 'a;b:80', 'a,b:80', 'a=b:80', 'not a host:12', 'http://:80', 'http://', ':8080', 'host_name.example:1', 'EXAMPLE.com:8080', 'a b:80',
  'socks5://127.0.0.1', 'http://1.2.3.4:5/', 'http://proxy:8080//', '[::1]:8080', 'http://[fe80::1]:1', 'a.b.c.d.e:1234', 'ünï.example:80', 'localhost:99999999999'];
const settings = [undefined, null, {}, { mode: 'bogus', server: 5 }, { mode: 'off', server: ' 127.0.0.1:7890 ' }, { mode: 'manual', server: '127.0.0.1:7890' }, { mode: 'manual', server: '' },
  { mode: 'manual', server: 'me:secret@h:1' }, { mode: 'off', server: 'garbage' }, { mode: 'system', server: 'x'.repeat(400) }, { mode: 'manual', server: 'socks5://h:1' }];
const strip = (r) => (r.error ? { error: r.error } : { url: r.url, auth: r.auth });
const out = {
  typed: typed.map((t) => ({ text: t, ...strip(parseProxyServer(t)) })),
  settings: settings.map((s) => ({ input: s ?? null, ...normalizeProxySettings(s) })),
};
writeFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), 'proxy-golden.json'), JSON.stringify(out, null, 1));
console.log(out.typed.filter((t) => t.error).length, 'errors of', out.typed.length);
