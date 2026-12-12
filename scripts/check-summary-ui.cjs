// Production DOM handlers, without a WebView, Tauri or user recordings.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const read = file => fs.readFileSync(path.join(__dirname, '../desktop/ui', file), 'utf8');
const js = read('app.js');
function section(start, end) {
  const a = js.indexOf(start), b = js.indexOf(end, a + start.length);
  assert(a >= 0 && b > a, start);
  return js.slice(a, b);
}

const nodes = {}, handlers = {}, jumps = [];
function node(tag) {
  return {
    tag, children: [], classList: { toggle() {} },
    set textContent(text) { this.children = []; this.text = text; },
    appendChild(n) { this.children.push(...(n.tag === 'fragment' ? n.children : [n])); },
  };
}
const el = key => nodes[key] ??= node(key);
const ctx = vm.createContext({
  el, summaryArmed: null, detailTranslation: null,
  listen(event, handler) { handlers[event] = handler; },
  jumpToClock(seconds) { jumps.push(seconds); },
  document: {
    createElement: node, createDocumentFragment: () => node('fragment'),
    createTextNode: text => ({tag: 'text', text}),
  },
});
vm.runInContext([
  read('i18n.js'),
  section('function renderSummary(', 'el("meetSummaryCopy").addEventListener'),
  section('function clockToSeconds(', '/** Прокрутить к реплике'),
  section('function answerLine(', 'async function renderQa('),
  section('listen("solflow-extras-error"', '// --- вопрос к записи'),
  section('listen("solflow-summary-error"', 'let detailRenderId'),
].join('\n'), ctx);

const meeting = {
  state: 'done', seconds: 3700,
  summary: '## Задачи\n- <img src=x> Иван [0:08] [0:67] [1:00:60] [5:00:00]\nПодтверждение [1:01:02]',
};
ctx.renderSummary(meeting);
const [heading, item, paragraph] = el('meetSummaryText').children;
assert.equal(heading.text, 'Задачи');
assert.equal(item.className, 'summary-item');
assert.equal(item.children[0].text, '<img src=x> Иван ');
assert(item.children.every(n => ['text', 'button'].includes(n.tag)));
assert.equal(item.children.filter(n => n.tag === 'text').map(n => n.text).join(''),
  '<img src=x> Иван  [0:67] [1:00:60] [5:00:00]');
const links = [...item.children, ...paragraph.children].filter(n => n.tag === 'button');
assert.deepEqual(links.map(n => n.text), ['0:08', '1:01:02']);
for (const link of links) link.onclick();
assert.deepEqual(jumps, [8, 3662]);

ctx.detailTranslation = { summary: '• Review [0:00]' };
ctx.renderSummary(meeting);
el('meetSummaryText').children[0].children[1].onclick();
assert.equal(jumps.at(-1), 0);
vm.runInContext('UI_LANG = "en"', ctx);
handlers['solflow-summary-error']({payload: 'Модель не завершила ответ. Попробуйте ещё раз.'});
assert.equal(el('meetDetailStatus').text, 'Summary: The model did not finish its response. Try again.');
handlers['solflow-extras-error']({payload: 'Расшифровка не поместилась в контекст модели.'});
assert.equal(el('meetDetailStatus').text, 'Breakdown: The transcript exceeds the model’s context limit.');
handlers['solflow-summary-error']({payload: 'Unexpected backend error'});
assert.equal(el('meetDetailStatus').text, 'Summary: Unexpected backend error');
console.log('PASS: summary timestamp links, plain text, translation and localized errors');
