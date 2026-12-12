// Real UI in isolated Chromium. Synthetic audio/text, mocked Tauri, no network.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const { pathToFileURL } = require('node:url');
const path = require('node:path');
const fs = require('node:fs');
const assert = require('node:assert/strict');
const { version } = require('../desktop/src-tauri/tauri.conf.json');
(async () => {
  const output = process.argv[2]; fs.mkdirSync(output, { recursive: true });
  const browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BINARY });
  try {
    for (const [language, theme, width, height] of [
      ['ru', 'dark', 1440, 920], ['en', 'light', 920, 720], ['ru', 'light', 700, 520],
    ]) {
      const context = await browser.newContext({ viewport: { width, height } });
      const page = await context.newPage(); const errors = [];
      page.on('pageerror', e => errors.push(e.message));
      await page.route(/^https?:/, route => route.abort());
      await page.addInitScript(({ language, theme, version }) => {
        localStorage.setItem('solflow-lang', language);
        const listeners = {}; window.testCalls = [];
        window.emitTestEvent = (event, payload) => listeners[event]?.({payload});
        const settings = { language, theme, history_limit: 50 };
        let map = { title: 'Sol Flow: следующая версия', source:'synthetic', revised:1,
          branches:[
            {title:'Быстрая диктовка',points:['Вставлять текст после распознавания.','Глубокую правку запускать отдельно.']},
            {title:'Говорящие',points:['Проверять смешанные фрагменты.','Разрешить ручное назначение голоса.']},
            {title:'Карта записи',points:['Выделять главную тему и подтемы.','Редактировать карточки и сохранять PNG/SVG.']},
            {title:'Android',points:['Не загружать Qwen на телефон.','Показывать карту с компьютера.']},
            {title:'Проверка',points:['Протестировать на Mac, Windows и Android.','Сохранить прошлую версию перед обновлением.']},
            {title:'Публикация',points:['Дождаться подтверждения релиза.']}
          ]};
        const initialMap=structuredClone(map);let mapError=null;
        window.mapTest={
          clear:()=>{map=null;mapError=null;},
          fail:()=>{mapError='Synthetic generation failure';listeners['solflow-map-error']?.({payload:{id:123,error:mapError}});},
          complete:()=>{map=structuredClone(initialMap);mapError=null;listeners['solflow-map-ready']?.({payload:123});}
        };
        const meeting = { id: 123, title: 'Обсуждение новой версии', at: 1788367931560, seconds: 16,
          state: 'done', imported: true, speakers: 2, names: { '0': 'Иван', '1': 'Анна' }, audio: true,
          phase: null, summary: '## Договорились\n- Проверить диаризацию на двух устройствах. [0:08]', project: null };
        window.setTestPhase = (phase, progress = null) => Object.assign(meeting, { phase, progress });
        let segments = [
          { s: 0, e: 4, text: 'Давайте проверим запись. Согласна, начинаем.', voices: [0, 1] },
          { s: 4, e: 8, text: 'Мне важно быстро находить спорные места и слушать их.', spk: 0 },
          { s: 8, e: 12, text: 'А затем можно выбрать, кто произнёс эту реплику.', spk: 1 },
          { s: 12, e: 16, text: 'После этого проверим результат на телефоне.' },
        ];
        // A valid silent 16-second WAV exercises seek/play/pause without user audio.
        const buffer = new ArrayBuffer(44 + 16000 * 2 * 16), v = new DataView(buffer);
        const str = (at, s) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
        str(0, 'RIFF'); v.setUint32(4, buffer.byteLength - 8, true); str(8, 'WAVEfmt ');
        v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
        v.setUint32(24, 16000, true); v.setUint32(28, 32000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
        str(36, 'data'); v.setUint32(40, buffer.byteLength - 44, true);
        const audioUrl = URL.createObjectURL(new Blob([buffer], { type: 'audio/wav' }));
        window.__TAURI__ = {
          event: { listen: async (event, fn) => { listeners[event] = fn; return () => {}; } },
          core: { convertFileSrc: () => audioUrl, invoke: async (command, args) => {
            window.testCalls.push([command, args]);
            switch (command) {
              case 'get_settings': return settings;
              case 'downloader_ready': return true;
              case 'meeting_import_url': return null;
              case 'app_version': return version;
              case 'check_startup_notice': return { kind: 'hidden' };
              case 'check_update': return { current: version, latest: version };
              case 'os_name': return navigator.userAgent.includes('Mac') ? 'macOS' : 'Windows';
              case 'machine_chip': return navigator.userAgent.includes('Mac') ? 'Apple Silicon' : 'Intel';
              case 'projects_list': return Array.from({length: innerWidth === 700 ? 20 : 2},
                (_, i) => ({ id: 'p' + i, name: 'Проект ' + (i + 1) }));
              case 'meetings_list': return [structuredClone(meeting)];
              case 'meeting_segments': return structuredClone(segments);
              case 'meeting_audio_path': return '/synthetic/audio.wav';
              case 'meeting_assign_speaker': {
                if (JSON.stringify(segments[args.index]) !== JSON.stringify(args.expected)) throw new Error('stale edit');
                segments[args.index] = { ...segments[args.index], spk: args.speaker, voices: [] }; return;
              }
              case 'meeting_rename_speaker': meeting.names[args.speaker] = args.name; return;
              case 'meeting_map': return {map:structuredClone(map),stale:false,error:mapError};
              case 'meeting_map_save':
                if(JSON.stringify(args.expected)!==JSON.stringify(map)) throw Error('stale map');
                map={...args.map,revised:map.revised+1};return;
              case 'meeting_map_export': return '/synthetic/map.'+args.format;
              case 'meeting_extras': return { kind: null, items: {} };
              case 'summary_state': return [true, 2440]; case 'diarize_status': return [false, 27, true];
              case 'trash_list': case 'list_models': case 'list_languages': case 'history_list':
              case 'list_input_devices': case 'meeting_translations': case 'meeting_breakdowns': case 'meeting_qa': case 'translate_languages': return [];
              case 'sync_status': return { connected: false, running: false, configured_yandex: false, configured_google: false };
              case 'meetings_audio_usage': return 0;
              case 'ui_state': queueMicrotask(() => listeners['solflow-state']?.({ payload: { phase: 'ready', model: 'GigaAM', accessibility: true } })); return;
              default: return false;
            }
          } },
        };
      }, { language, theme, version });
      await page.goto(pathToFileURL(path.resolve(__dirname, '../desktop/ui/index.html')).href);
      await page.locator('[data-page="meetings"]').click();
      await page.locator('#meetingList .meeting .model-name').first().click();
      await page.locator('#meetSegments .segment').first().waitFor();
      assert.equal(await page.locator('#meetSegments .segment').count(), 4);
      assert.equal(await page.locator('.needs-review').count(), 1);
      assert.equal(await page.locator('html').getAttribute('data-theme'), theme);
      const content = page.locator('#content');
      const checkLayout = async () => {
        const columns = await content.evaluate(e => e.clientWidth >= 1000);
        assert.equal(await page.locator('.workbench-tabs').isVisible(), !columns);
        assert.equal(await page.locator('#meetSummaryText').isVisible(), columns);
        assert(await content.evaluate(e => e.scrollWidth <= e.clientWidth + 1), 'horizontal overflow');
        return columns;
      };
      const columns = await checkLayout();
      if (width === 700) {
        assert(await page.locator('#sidebar .nav').evaluate(e => e.scrollHeight > e.clientHeight));
        assert(await page.locator('#footVersion').evaluate(e => e.getBoundingClientRect().bottom <= innerHeight));
      }
      // The minimum and default windows have tabs, a wide window has both panes.
      assert.equal(columns, width === 1440);
      await page.locator('#sidebarResize').press('End');
      assert.equal(await checkLayout(), false);
      await page.locator('#sidebarResize').press('Home');
      assert.equal(await checkLayout(), columns);

      // Unknown type + an installed summary model must not trigger classification on open.
      await page.waitForSelector('#meetKindSelect:enabled option[value="auto"]', {state:'attached'});
      assert.equal(await page.locator('#meetKindSelect').inputValue(), '');
      assert(!await page.evaluate(() => testCalls.some(([c]) => c === 'meeting_kind_detect')));
      await page.locator('#meetSpeakers').click();
      await page.locator('#speakersAutoModel').waitFor();
      assert(await page.locator('#speakersMenu').evaluate(e => {
        const rect = e.getBoundingClientRect();
        return rect.left >= document.getElementById('content').getBoundingClientRect().left &&
          rect.right <= innerWidth && rect.top >= 0 && rect.bottom <= innerHeight;
      }));
      await page.keyboard.press('Escape');
      assert(!await page.locator('#speakersMenu').isVisible());

      // A backend job may already be running. Never show a fake percentage or a second start.
      await page.evaluate(() => { setTestPhase('classifying'); return refreshMeetings(); });
      await page.locator('#meetWorkRow').waitFor();
      const label = await page.locator('#meetWorkLabel').textContent();
      assert(label && !(await page.locator('#meetInfo').textContent()).includes(label));
      assert.equal(await page.locator('#meetWorkBar').getAttribute('aria-valuenow'), null);
      for (const id of ['meetKindSelect', 'meetSpeakers', 'meetSummary', 'meetAgain']) {
        assert(await page.locator('#' + id).isDisabled(), id);
      }
      await checkLayout();
      await page.locator('#meetWorkCancel').click();
      assert(await page.evaluate(() => testCalls.some(([c, a]) => c === 'meeting_cancel' && a.id === 123)));
      await page.evaluate(() => { setTestPhase(null); return refreshMeetings(); });
      await page.waitForSelector('#meetSpeakers:enabled');
      await page.waitForFunction(() => document.getElementById('meetAudio').readyState >= 1);
      await page.locator('.segment-clock').nth(1).click();
      await page.waitForFunction(() => !document.getElementById('meetAudio').paused);
      assert((await page.locator('#meetAudio').evaluate(e => e.currentTime)) >= 4);
      await page.locator('#meetSpeed').selectOption('1.5');
      assert.equal(await page.locator('#meetAudio').evaluate(e => e.playbackRate), 1.5);
      await page.locator('#meetRewind').click();
      assert((await page.locator('#meetAudio').evaluate(e => e.currentTime)) < 1);
      await page.locator('#meetAudio').evaluate(e => e.pause());
      await page.locator('#meetReviewHint').click();
      assert.equal(await page.locator('#meetReviewHint').getAttribute('aria-pressed'), 'true');
      await page.waitForFunction(() => document.querySelectorAll('#meetSegments .segment').length === 2);
      await page.locator('.segment-voice').first().selectOption('1');
      await page.waitForFunction(() => document.querySelectorAll('#meetSegments .segment').length === 1);
      const call = await page.evaluate(() => testCalls.find(([c]) => c === 'meeting_assign_speaker'));
      assert.equal(call[1].speaker, 1); assert.equal(call[1].index, 0);
      assert.equal(call[1].expected.text, 'Давайте проверим запись. Согласна, начинаем.');
      // Completing the last correction should reveal all rows again.
      await page.locator('.segment-voice').first().selectOption('0');
      await page.waitForFunction(() => document.querySelectorAll('#meetSegments .segment').length === 4);
      assert.equal(await page.locator('#meetSpeakerFilter').inputValue(), '');
      assert(!await page.locator('#meetReviewHint').isVisible());
      if (!columns) {
        await page.locator('#meetAnalysisTab').click();
        assert(await page.locator('#meetSummaryText').isVisible());
        assert(!(await page.locator('#meetTranscript').isVisible()));
        await page.locator('#meetAnalysisTab').press('Home');
        assert(await page.locator('#meetTranscript').isVisible());
        await page.locator('#meetTextTab').press('End');
      }
      await page.locator('#meetSummaryText .qa-time').click();
      assert(await page.locator('#meetTranscript').isVisible());
      assert.equal(await page.locator('#meetSegments .segment.jumped').getAttribute('data-index'), '2');
      assert(await page.locator('#speakersPanel').isVisible());
      await page.locator('#speakersPanel summary').click();
      assert(await page.locator('#speakerName0').isVisible());
      await page.locator('#speakersPanel summary').click();
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await page.screenshot({ path: path.join(output, `workbench-${language}-${theme}-${width}.png`), fullPage: true });
      assert.equal(await page.locator('#meetMap svg').count(),1);
      assert(await page.locator('#meetMap').evaluate(e=>e.parentElement.contains(document.getElementById('meetSummary'))));
      await page.locator('#meetMap').click();
      await page.locator('#recordingMapDialog[open]').waitFor();
      assert.equal(await page.locator('#solflow-watermark').count(),1);
      await page.screenshot({path:path.join(output,`map-${language}-${width}.png`)});
      const toolbar=page.locator('.sf-map-toolbar');
      await toolbar.getByRole('button',{name:language==='ru'?'Изменить':'Edit',exact:true}).click();
      await page.locator('.sf-map-editor input').first().fill('План развития Sol Flow');
      await page.locator('.sf-map-editor button[type="submit"]').click();
      await page.waitForFunction(()=>document.querySelector('.sf-map-editor').hidden);
      for(const format of ['SVG','PNG']) {
        await toolbar.getByRole('button',{name:format,exact:true}).click();
        await page.waitForFunction(f=>testCalls.some(([c,a])=>c==='meeting_map_export'&&a.format===f),format.toLowerCase());
        const data=await page.evaluate(f=>testCalls.find(([c,a])=>c==='meeting_map_export'&&a.format===f)[1].bytes,format.toLowerCase());
        const bytes=Buffer.from(data);fs.writeFileSync(path.join(output,`export-${language}.${format.toLowerCase()}`),bytes);
        if(format==='SVG') {assert(bytes.toString().includes('solflow-watermark'));assert(bytes.toString().includes('План развития'));}
        else assert.deepEqual([...bytes.subarray(0,8)],[137,80,78,71,13,10,26,10]);
      }
      assert((await page.locator('.sf-map-note').textContent()).includes('/synthetic/map.png'));
      await page.locator('#recordingMapClose').click();
      await page.evaluate(async()=>{mapTest.clear();await renderRecordingMap(meetRows.find(r=>r.id===123));});
      await page.locator('#meetMap').click();
      await page.locator('#meetMapCard[data-state="working"]').waitFor();
      await page.evaluate(()=>mapTest.fail());
      await page.locator('#meetMapCard[data-state="error"]').waitFor();
      assert((await page.locator('#meetMapHint').textContent()).includes('Synthetic generation failure'));
      await page.evaluate(async()=>renderRecordingMap(meetRows.find(r=>r.id===123)));
      assert((await page.locator('#meetMapHint').textContent()).includes('Synthetic generation failure'));
      await page.locator('#meetMapCardAction').click();
      await page.evaluate(()=>mapTest.complete());
      await page.locator('#recordingMapDialog[open]').waitFor();
      await page.locator('#recordingMapClose').click();
      await page.locator('#meetMapCard[data-state="ready"]').waitFor();
      assert(await page.locator('#meetMapPreview').isVisible());
      const safety=await page.evaluate(()=>{
        const map={title:'<script>alert(1)</script>',branches:[{title:'A & B',points:['<image href="https://evil.invalid">']} ]};
        const result=SolFlowMap.svg(map);const dom=new DOMParser().parseFromString(result.text,'image/svg+xml');
        return {scripts:dom.querySelectorAll('script,image,parsererror').length,text:dom.querySelector('title').textContent};
      });
      assert.equal(safety.scripts,0);assert.equal(safety.text,'<script>alert(1)</script>');
      if (!columns) await page.locator('#meetTextTab').click();
      await page.locator('.segment-clock').first().click();
      await page.locator('#meetBack').click();
      assert(await page.locator('#meetAudio').evaluate(e => e.paused && !e.getAttribute('src')));
      await page.locator('#meetUrl').fill('https://www.youtube.com/watch?v=demo');
      assert(await page.locator('#youtubeSession').isVisible());
      assert.equal(await page.locator('#youtubeBrowser').inputValue(), '');
      await page.locator('#meetUrlGo').click();
      await page.waitForFunction(()=>testCalls.some(([c])=>c==='meeting_import_url'));
      assert.equal(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_import_url').at(-1)[1].browser),null);
      assert.equal(await page.locator('#meetUrl').inputValue(),'https://www.youtube.com/watch?v=demo');
      await page.locator('#meetUrl').fill('https://youtu.be/demo2');
      await page.locator('#youtubeBrowser').selectOption('firefox');
      await page.locator('#meetUrlGo').click();
      await page.waitForFunction(()=>testCalls.filter(([c])=>c==='meeting_import_url').length===2);
      assert.equal(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_import_url').at(-1)[1].browser),'firefox');
      assert.equal(await page.locator('#youtubeBrowser').inputValue(),'');
      assert(await page.locator('#youtubeSession').isVisible());
      await page.locator('#meetUrl').fill('https://rutube.ru/video/demo');
      assert(!(await page.locator('#youtubeSession').isVisible()));
      assert(!(await page.locator('#rutubeConnectionHint').isVisible()));
      const rutubeFailure = {url:'https://rutube.ru/video/demo', error:'Не удалось подключиться к Rutube. Если включён VPN или прокси, попробуйте отключить его и повторить загрузку.'};
      await page.evaluate(p => emitTestEvent('solflow-rutube-connection-failed', p), rutubeFailure);
      assert(await page.locator('#rutubeConnectionHint').isVisible());
      assert.equal(await page.locator('#rutubeRetry').textContent(), language==='en'?'Retry':'Повторить');
      assert((await page.locator('#rutubeConnectionText').textContent()).includes(language==='en'?'If a VPN or proxy':'Если включён VPN'));
      await page.locator('#rutubeConnectionHint').screenshot({path:path.join(output,`rutube-hint-${language}-${width}.png`)});
      await page.locator('#rutubeRetry').click();
      await page.waitForFunction(()=>testCalls.filter(([c])=>c==='meeting_import_url').length===3);
      assert.deepEqual(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_import_url').at(-1)[1]),{url:rutubeFailure.url,browser:null});
      assert(!(await page.locator('#rutubeConnectionHint').isVisible()));
      await page.evaluate(p => emitTestEvent('solflow-rutube-connection-failed', p), rutubeFailure);
      await page.locator('#meetUrl').fill('https://youtube.com.evil.test/watch');
      assert(!(await page.locator('#rutubeConnectionHint').isVisible()));
      await page.evaluate(p => emitTestEvent('solflow-rutube-connection-failed', p), rutubeFailure);
      assert(!(await page.locator('#rutubeConnectionHint').isVisible()));
      assert.equal(await page.locator('#meetUrl').inputValue(),'https://youtube.com.evil.test/watch');

      assert(!(await page.locator('#youtubeSession').isVisible()));
      // Deletion needs two consecutive clicks inside one open menu, never one.
      await page.evaluate(()=>openMeeting(123));
      await page.locator('#meetMore').click();
      await page.locator('#meetDelete').click();
      assert(await page.locator('#meetMoreMenu').isVisible());
      assert.equal(await page.locator('#meetMore').getAttribute('aria-expanded'),'true');
      assert.equal(await page.locator('#meetDeleteLabel').textContent(),language==='en'?'Really delete?':'Точно удалить?');
      assert.equal(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_delete').length),0);
      await page.locator('#meetInfo').click();
      assert(!(await page.locator('#meetMoreMenu').isVisible()));
      await page.locator('#meetMore').click();
      assert.equal(await page.locator('#meetDeleteLabel').textContent(),language==='en'?'Delete':'Удалить');
      await page.locator('#meetDelete').click();
      await page.locator('#meetMore').click();
      assert(!(await page.locator('#meetMoreMenu').isVisible()));
      await page.locator('#meetMore').click();
      assert.equal(await page.locator('#meetDeleteLabel').textContent(),language==='en'?'Delete':'Удалить');
      await page.locator('#meetAgain').click();
      assert(!(await page.locator('#meetMoreMenu').isVisible()));
      assert.equal(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_transcribe').length),1);
      await page.locator('#meetMore').click();
      await page.locator('#meetAutoTitle').click();
      assert(!(await page.locator('#meetMoreMenu').isVisible()));
      await page.waitForFunction(()=>testCalls.filter(([c])=>c==='meeting_autotitle').length===1);
      await page.locator('#meetMore').click();
      await page.locator('#meetDelete').click();
      await page.locator('#meetDelete').click();
      assert.deepEqual(await page.evaluate(()=>testCalls.filter(([c])=>c==='meeting_delete')),[['meeting_delete',{id:123}]]);
      assert(!(await page.locator('#meetMoreMenu').isVisible()));
      assert(await page.locator('#meetHome').isVisible());
      await page.evaluate(()=>openMeeting(123));
      await page.locator('#meetMore').click();
      assert.equal(await page.locator('#meetDeleteLabel').textContent(),language==='en'?'Delete':'Удалить');
      await page.evaluate(()=>showPage('settings'));
      await page.locator('#installDownloader').waitFor();
      assert.equal(await page.locator('#installDownloader').textContent(),language==='en'?'Update downloader':'Обновить загрузчик');
      assert.deepEqual(errors, []);
      console.log(`${language}/${theme}/${width}: review, correction, seek, speed, pause, panes and layout passed`);
      await context.close();
    }
  } finally { await browser.close(); }
})().catch(e => { console.error(e); process.exitCode = 1; });
