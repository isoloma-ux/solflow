// Offline DOM-independent checks of production UI functions. No Tauri or user data.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const source = fs.readFileSync(path.join(__dirname, '../desktop/ui/app.js'), 'utf8');
function section(start, end) {
  const a = source.indexOf(start), b = source.indexOf(end, a + start.length);
  assert(a >= 0 && b > a, start);
  return source.slice(a, b);
}
function node() {
  const classes = new Set();
  return {
    style: {}, dataset: {}, attributes: {},
    classList: {
      add: name => classes.add(name), remove: name => classes.delete(name),
      contains: name => classes.has(name),
      toggle: (name, enabled) => enabled ? classes.add(name) : classes.delete(name),
    },
    setAttribute(key, value) { this.attributes[key] = value; },
    removeAttribute(key) { delete this.attributes[key]; },
    querySelector(selector) { assert.equal(selector, '.segment-text'); return this; },
    replaceChildren(text) { this.text = text; },
  };
}
const nodes = {}, el = key => nodes[key] ??= node();
const ctx = vm.createContext({
  el, t: (key, ...args) => key.replace(/\{(\d+)\}/g, (_, i) => args[i]),
  plural: n => String(n), highlighted: text => '*' + text,
  detailId: 7, detailTranslation: null, findIndex: 0, navigator: { clipboard: {} },
  listen: (_, callback) => { ctx.result = callback; },
});
vm.runInContext([
  section('function stateLabel(', '// --- встречи: список'),
  section('function renderDetailWork(', '/** Реплики в таймлайн'),
  section('let playbackRows =', 'el("meetAudio").addEventListener("timeupdate"'),
  section('listen("solflow-diarize-result"', 'clearableSearch("meetFind"'),
  section('async function copyMeetingText(', 'async function exportMeeting('),
].join('\n'), ctx);

const bar = el('meetWorkBar');
for (const progress of [0, 42, null, 99, undefined]) {
  const known = Number.isFinite(progress);
  ctx.renderDetailWork({phase: 'diarizing', progress});
  assert.equal(bar.classList.contains('busy'), !known);
  assert.equal(bar.attributes['aria-valuenow'], known ? String(progress) : undefined);
  assert.equal(el('meetWorkFill').style.width, known ? progress + '%' : '');
  assert.equal(el('meetWorkPercent').textContent, known ? progress + '%' : '');
  assert.equal(el('meetWorkLabel').textContent, 'Разделяю говорящих');
}
ctx.renderDetailWork({phase: 'speaker_queue'});
assert.match(el('meetWorkLabel').textContent, /очереди/);
ctx.renderDetailWork({});
assert(el('meetWorkRow').hidden);
const status = el('meetDetailStatus');
ctx.result({payload: {id: 8, status: 'failed', error: 'wrong meeting'}});
assert.equal(status.textContent, undefined);
ctx.result({payload: {id: 7, status: 'failed', error: 'fixture'}});
assert.match(status.textContent, /fixture/);

function segment(s, e, index) {
  const row = node();
  row.classList.add('segment');
  row.dataset = {s, e, index};
  return row;
}
const rows = [segment(0, 20, 0), segment(1, 2, 1), segment(4, 7, 2)];
const box = el('meetSegments');
box.children = rows;
box.querySelectorAll = selector => rows.filter(r => selector === '.segment' || r.classList.contains('found'));
const audio = el('meetAudio');
audio.currentTime = 0;
ctx.indexPlayback(box);
function seek(time) {
  audio.currentTime = time;
  ctx.highlightPlayback();
  for (const r of rows) {
    assert.equal(r.classList.contains('playing'), r.dataset.s <= time && time < r.dataset.e);
  }
}
[0, 1, 2, 4, 7, 20, 5].forEach(seek);
rows.push(segment(3, 5, 3)); // out-of-order overlapping window
ctx.indexPlayback(box, true);
[0, 1, 3, 4, 5, 6, 8, 20].forEach(seek);
ctx.detailSegments = ['проект', 'день', 'Проектор', 'вчера'].map(text => ({text}));
function find(value, count) {
  el('meetFind').value = value;
  ctx.highlightTranscript();
  assert.equal(box.querySelectorAll('.segment.found').length, count);
  assert.equal(el('meetFindCount').hidden, !value.trim());
}
find('проЕкт', 2);
find('день', 1);
assert.equal(rows[2].text, 'Проектор');
ctx.detailTranslation = {segments: ['project', 'day', 'projector', 'yesterday']};
find('day', 2);
find('', 0);
assert.equal(rows[3].text, 'yesterday');

(async () => {
  ctx.navigator.clipboard.writeText = async () => { throw Error('denied'); };
  await ctx.copyMeetingText('test', 'ok');
  assert.match(status.textContent, /Не удалось/);
  ctx.navigator.clipboard.writeText = async () => { ctx.detailId = 8; };
  await ctx.copyMeetingText('test', 'wrong meeting');
  assert.match(status.textContent, /Не удалось/);
  await ctx.copyMeetingText('test', 'ok');
  assert.equal(status.textContent, 'ok');
  console.log('PASS: meeting progress, result routing, playback, translated search and clipboard');
})().catch(error => { console.error(error); process.exitCode = 1; });
