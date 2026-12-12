// Exercise the actual desktop view and change handlers without Tauri, model files or user data.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const read = file => fs.readFileSync(path.join(__dirname, '../desktop/ui', file), 'utf8');
const js = read('app.js');
const html = read('index.html').match(/<select id="meetKindSelect"[\s\S]*?<\/select>/)[0];
assert.match(html, /<option value=""[^>]*disabled[^>]*selected/);
assert.match(html, /<option value="meeting">Встреча<\/option>/);
assert.equal((js.match(/invoke\(["']meeting_kind_detect["']/g) || []).length, 1);

function section(start, end) {
  const a = js.indexOf(start), b = js.indexOf(end, a + start.length);
  assert(a >= 0 && b > a, start);
  return js.slice(a, b);
}
function node() {
  return {
    children: [], dataset: {},
    set textContent(text) { this.children = []; this.text = text; },
    appendChild(child) { this.children.push(child); },
    add(option) { this.auto = option; option.remove = () => { this.auto = null; }; },
    querySelector(selector) { assert.equal(selector, 'option[value="auto"]'); return this.auto; },
    addEventListener(name, fn) { this[name] = fn; },
  };
}

const elements = {}, events = {}, calls = [];
const el = key => elements[key] ??= node();
const select = el('meetKindSelect');
const first = {id: 1, state: 'done'}, second = {id: 2, state: 'done'};
let ready = false, started = true, refreshes = 0, message = '', delayed;
const kinds = new Map();
const ctx = vm.createContext({
  detailId: 1, meetRows: [first, second], el, t: text => text,
  document: { createElement: node },
  Option: class { constructor(text, value) { this.text = text; this.value = value; } },
  renderRecordingMap() {}, showDetailStatus(text) { message = text; },
  listen(name, fn) { events[name] = fn; },
  async refreshMeetings() { refreshes++; },
  async invoke(command, args) {
    calls.push(command);
    switch (command) {
      case 'meeting_extras': return {kind: kinds.get(args.id) || '', items: {}};
      case 'summary_state': return delayed || [ready, 2440]; // Only a file presence check.
      case 'meeting_set_kind': kinds.set(args.id, args.kind); break;
      case 'meeting_kind_detect': return started;
      default: assert.fail(command);
    }
  },
});
vm.runInContext([
  section('const EXTRA_TITLES =', '/** Карточка разбора'),
  section('let extrasRequest =', 'el("meetDerive").addEventListener('),
  section('listen("solflow-extras"', 'listen("solflow-extras-error"'),
].join('\n'), ctx);
const choose = value => { select.value = value; return select.change(); };
const finish = (id, status) => events['solflow-kind-result']({payload: {id, status}});

(async () => {
  await ctx.renderExtras(first);
  assert(!select.disabled && !select.auto);
  assert.equal(select.value, '');
  assert.equal(el('deriveItems').children[0].dataset.derive, 'tasks');
  ready = true;
  await ctx.renderExtras(first);
  assert.equal(select.auto.value, 'auto');
  for (const phase of ['classifying', 'diarizing', 'summarizing', null]) {
    first.phase = phase;
    await ctx.renderExtras(first);
    assert.equal(select.disabled, !!phase);
    if (phase) await choose('auto'); // A stale event during a busy phase must not dispatch.
  }
  events['solflow-extras']({payload: 1});
  await ctx.renderExtras(first);
  assert(calls.every(c => c === 'meeting_extras' || c === 'summary_state'));
  await choose('meeting');
  assert.equal(kinds.get(1), 'meeting');
  assert(!select.auto);
  await choose('interview');
  assert.equal(kinds.get(1), 'interview');
  assert.equal(el('deriveItems').children[0].dataset.derive, 'quotes');
  assert(!calls.includes('meeting_kind_detect'));

  kinds.delete(1);
  await ctx.renderExtras(first);
  await choose('auto');
  await choose('auto');
  assert.equal(calls.filter(c => c === 'meeting_kind_detect').length, 1);
  assert(select.disabled);
  await finish(2, 'failed');
  assert.equal(message, '');
  await finish(1, 'failed');
  assert.match(message, /вручную/);
  assert(!select.disabled);
  message = '';
  await choose('auto');
  await finish(1, 'cancelled');
  assert.match(message, /вручную/);
  started = false;
  await choose('auto');
  assert.equal(refreshes, 1);
  assert(!select.disabled);
  started = true;
  await choose('auto');
  kinds.set(1, 'talk');
  await finish(1, 'done');
  assert.equal(select.value, 'talk');
  assert(!select.disabled && !select.auto);

  // The model presence check for A may return only after B is already visible.
  kinds.delete(1);
  let resolve;
  delayed = new Promise(done => { resolve = done; });
  const slow = ctx.renderExtras(first);
  await Promise.resolve();
  ctx.detailId = 2;
  kinds.set(2, 'other');
  await ctx.renderExtras(second);
  resolve([true, 2440]);
  await slow;
  assert.equal(select.value, 'other');
  assert(!select.auto);
  console.log('PASS: passive recording view, manual type, explicit detection, cancellation and stale responses');
})().catch(error => { console.error(error); process.exitCode = 1; });
