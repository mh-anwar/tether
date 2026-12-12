// Link detection in texts (ui/messages.js). Run: node --test testing/ui/links.test.js
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { linkify } = require('../../ui/messages.js');

/** The links found in `text`, as [kind, text as written, address]. */
const links = (text) => linkify(text).filter((p) => p.kind !== 'text').map((p) => [p.kind, p.text, p.href]);
/** The parts joined back must always give the original text. */
const roundTrip = (text) => assert.equal(linkify(text).map((p) => p.text).join(''), text);

test('web links with and without a scheme', () => {
  assert.deepEqual(links('Slides: https://example.com/q3-review'), [['url', 'https://example.com/q3-review', 'https://example.com/q3-review']]);
  assert.deepEqual(links('go to www.example.org/menu today'), [['url', 'www.example.org/menu', 'https://www.example.org/menu']]);
  assert.deepEqual(links('tickets at example.com/tix?id=4#seat'), [['url', 'example.com/tix?id=4#seat', 'https://example.com/tix?id=4#seat']]);
  assert.deepEqual(links('t.me/somebody and bbc.co.uk'), [['url', 't.me/somebody', 'https://t.me/somebody'], ['url', 'bbc.co.uk', 'https://bbc.co.uk/']]);
  assert.deepEqual(links('HTTPS://EXAMPLE.COM/A'), [['url', 'HTTPS://EXAMPLE.COM/A', 'https://example.com/A']]);
  assert.deepEqual(links('http://127.0.0.1:8080/x'), [['url', 'http://127.0.0.1:8080/x', 'http://127.0.0.1:8080/x']]);
});

test('punctuation after a link stays text', () => {
  assert.deepEqual(links('Look: https://example.com/a.'), [['url', 'https://example.com/a', 'https://example.com/a']]);
  assert.deepEqual(links('(see example.com/page)'), [['url', 'example.com/page', 'https://example.com/page']]);
  assert.deepEqual(links('https://en.wikipedia.org/wiki/Mercury_(planet), nice'),
    [['url', 'https://en.wikipedia.org/wiki/Mercury_(planet)', 'https://en.wikipedia.org/wiki/Mercury_(planet)']]);
  assert.deepEqual(links('"https://example.com/q?a=1&b=2"!'), [['url', 'https://example.com/q?a=1&b=2', 'https://example.com/q?a=1&b=2']]);
  assert.deepEqual(links('example.com...'), [['url', 'example.com', 'https://example.com/']]);
  assert.deepEqual(links('it is example.com。'), [['url', 'example.com', 'https://example.com/']]);
  for (const t of ['Look: https://example.com/a.', '(see example.com/page)', 'a [https://x.io/b] c']) roundTrip(t);
});

test('unicode in links and around them', () => {
  assert.deepEqual(links('東京 https://ja.wikipedia.org/wiki/東京 です'),
    [['url', 'https://ja.wikipedia.org/wiki/東京', 'https://ja.wikipedia.org/wiki/%E6%9D%B1%E4%BA%AC']]);
  assert.deepEqual(links('bücher.de/neu'), [['url', 'bücher.de/neu', 'https://xn--bcher-kva.de/neu']]);
  assert.deepEqual(links('\u{1F389} party.com!'), [['url', 'party.com', 'https://party.com/']]);
  roundTrip('\u{1F389} party.com! مرحبا example.org');
});

test('things that are not links', () => {
  for (const t of ['e.g. this', 'i.e. that', 'Node.js rocks', 'file.txt', 'v1.2.3', 'ok.so', '3.14',
    'a.m. or p.m.', 'hello.world', 'javascript:alert(1)', 'file:///etc/passwd', 'data:text/html,hi',
    'ftp://example.com', 'nothing here']) {
    assert.deepEqual(links(t), [], t);
  }
  // A web link never comes out with another scheme.
  for (const p of linkify('javascript:https://x.com file://example.com/a https://ok.com')) {
    if (p.kind === 'url') assert.match(p.href, /^https?:\/\//);
  }
});

test('email addresses', () => {
  assert.deepEqual(links('write to jo.smith+tether@mail.example.com.'), [['email', 'jo.smith+tether@mail.example.com', 'mailto:jo.smith+tether@mail.example.com']]);
  assert.deepEqual(links('@handle and a@b'), []);
});

test('phone numbers, and numbers that are not', () => {
  assert.deepEqual(links('Call +1 555 010 1234 now'), [['phone', '+1 555 010 1234', 'tel:+15550101234']]);
  assert.deepEqual(links('Office (555) 010-1234.'), [['phone', '(555) 010-1234', 'tel:5550101234']]);
  assert.deepEqual(links('ring 1-800-555-0199'), [['phone', '1-800-555-0199', 'tel:18005550199']]);
  assert.deepEqual(links('06 12 34 56 78'), [['phone', '06 12 34 56 78', 'tel:0612345678']]);
  assert.deepEqual(links('07700 900123'), [['phone', '07700 900123', 'tel:07700900123']]);
  assert.deepEqual(links('5555550123'), [['phone', '5555550123', 'tel:5555550123']]);
  for (const t of ['Your code is 482913', 'code: 4829 1366', 'G-482913', 'on 2024-01-02', '12.05.2024', 'at 10:30',
    'costs $1 000 000', '1 000 000 people', 'server 192.168.1.20', '10.100.200.250', 'room 1234', 'card 4111 1111 1111 1111',
    'order #555 0101 22', 'grew 5551234%', 'from 9 10 11 12', 'v2.0.10.1234', '555-0101']) {
    assert.deepEqual(links(t).filter(([k]) => k === 'phone'), [], t);
  }
});

test('several links in one text and long texts stay quick', () => {
  assert.equal(links('a.com b.org c.net https://d.io x@y.com +1 555 010 1234').length, 6);
  const long = `${'word '.repeat(4000)}example.com ${'a'.repeat(5000)}.${'b'.repeat(5000)} ${'1 '.repeat(3000)}`;
  const t0 = Date.now();
  linkify(long);
  assert.ok(Date.now() - t0 < 500, 'linkify took too long');
  roundTrip(long);
});
