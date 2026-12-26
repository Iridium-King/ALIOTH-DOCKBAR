const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const test = require('node:test');

const html = fs.readFileSync(path.join(__dirname, '..', 'settings.html'), 'utf8');
const source = html.slice(html.indexOf("    let _groupFolderStyle ="), html.indexOf('    function updateLabel('));

test('desktop transparency does not modify the panel or another widget', async () => {
  const saved = [];
  const panels = [];
  const ctx = {currentConfig:{widgets:{notes:{opacity:.88, bg_image:'previous.png'}, clock:{opacity:.65}}},
    updateWidget:async (id, settings) => saved.push({id, settings}),
    updateSidePanel:async (side,settings) => panels.push({side,settings}), updateLabel:() => {}};
  vm.createContext(ctx);
  vm.runInContext(html.slice(html.indexOf('    function setTimeWidgetTransparency('),
    html.indexOf('    const SIDE_PANEL_WIDGET_DEFS =')), ctx);
  vm.runInContext("setTimeWidgetTransparency('stopwatch',75)", ctx);
  assert.equal(ctx.currentConfig.widgets.notes.bg_image, 'previous.png');
  assert.equal(ctx.currentConfig.widgets.notes.opacity, .88);
  assert.equal(ctx.currentConfig.widgets.clock.opacity, .65);
  assert.equal(saved[0].settings.opacity, .25);
  vm.runInContext("setTimeWidgetTransparency('weather',40)", ctx);
  assert.equal(saved[1].id,'weather');
  assert.equal(saved[1].settings.opacity,.6);
  assert.equal(panels.length, 0);
});

test('dragging moves a card to the requested slot within its own tab only', async () => {
  const saved = [];
  const tabs = [{id:'a',widgets:['notes']}, {id:'b',widgets:['clock','weather','stopwatch','battery']}];
  const ctx = vm.createContext({currentConfig:{side_panels:{left:{tabs},right:{widgets:['world_clock']}}},
    document:{getElementById:()=>({})}, _syncSidePanelDiagram(){}, _syncSidePanelSummaryBadge(){},
    syncWidgetSidePanelBadges(){}, renderSidePanelsUI(){},
    fetch:async(_,req)=>{saved.push(JSON.parse(req.body));return {ok:true,json:async()=>({})};}});
  vm.runInContext(html.slice(html.indexOf('    const _spEditingTab ='),html.indexOf('    function ensureSidePanelsScaffold(')),ctx);
  vm.runInContext(html.slice(html.indexOf('    async function updateSidePanel('),html.indexOf('    function _syncSidePanelSummaryBadge(')),ctx);
  vm.runInContext("_spEditingTab.left='b'",ctx);
  async function drag(from,y) {
    const rows = ctx._getSidePanelCfg('left').widgets.map((widget,i) => ({
      dataset:{widget},classList:{add(){}, remove(){}},getBoundingClientRect:()=>({top:i*40,height:40})}));
    const box = {querySelectorAll:()=>rows};
    const event = {dataTransfer:{setData(){}}, clientY:y, preventDefault(){}};
    ctx.bindPanelReorder(box,'left');
    rows[from].ondragstart(event);
    box.ondragover(event);
    await box.ondrop(event);
  }
  await drag(0,180);
  assert.deepEqual(saved[0].settings.tabs[1].widgets,['weather','stopwatch','battery','clock']);
  await drag(3,0);
  assert.deepEqual(saved[1].settings.tabs[1].widgets,tabs[1].widgets);
  await drag(0,110);
  assert.deepEqual(saved[2].settings.tabs[1].widgets,['weather','stopwatch','clock','battery']);
  assert.deepEqual(saved[2].settings.tabs[0].widgets,['notes']);
  await drag(2,100);
  assert.equal(saved.length,3);
  assert.doesNotMatch(html,/moveSidePanelWidget\(/);
});

test('global appearance asks only about differing cards and applies selected panels together', async () => {
  const data = {side_panels:{left:{tabs:[{name:'A',widgets:['clock','notes']},{name:'B',widgets:['battery']}]},
    right:{widgets:['weather','stopwatch']}}, widgets:{
      clock:{panel_appearance:{opacity:.3}},notes:{panel_appearance:{widget_style:'neon'}},
      battery:{panel_appearance:{bg_image:'custom.png'}}, weather:{panel_appearance:{bg_color:'#333333'}},
      stopwatch:{opacity:.2}}};
  const writes=[], boxes={}, prompts=[];
  for(const side of ['left','right']){
    const elements={};
    boxes['sp_'+side+'_global']={dataset:{},querySelector:key=>elements[key]??={dataset:{}},querySelectorAll:()=>[]};
  }
  const ctx=vm.createContext({currentConfig:{},document:{getElementById:id=>boxes[id]||{}},
    updateLabel(){},renderSidePanelsUI(){},syncWidgetSidePanelBadges(){},
    fetch:async(_,req)=>{
      if(!req?.body)return {ok:true,json:async()=>data};
      writes.push(JSON.parse(req.body));
      return {ok:true,json:async()=>({config:data})};
    }});
  vm.runInContext(html.slice(html.indexOf('    const _spEditingTab ='),html.indexOf('    function ensureSidePanelsScaffold(')),ctx);
  vm.runInContext(html.slice(html.indexOf('    function widgetConflicts('),html.indexOf('    function panelCardAppearance(')),ctx);
  ctx.chooseWidgetOverrides=async conflicts=>{prompts.push([...conflicts.keys()]);return null;};
  ctx.syncGlobalAppearance('left',{widget_style:'oled',widget_opacity:.3});
  const field = key=>boxes.sp_left_global.querySelector(key);
  field('[data-scope]').value='left';
  await field('[data-apply]').onclick();
  assert.equal(writes.length,0);
  assert.deepEqual(prompts[0],['notes','battery']);
  ctx.chooseWidgetOverrides=async conflicts=>{prompts.push([...conflicts.keys()]);return ['battery'];};
  field('[data-scope]').value='both';
  await field('[data-apply]').onclick();
  assert.deepEqual(prompts[1],['notes','battery','weather']);
  assert.deepEqual(writes[0].widgets,{battery:{panel_appearance:{}}});
  assert.deepEqual(writes[0].side_panels.left,{widget_style:'oled',widget_color:'',widget_opacity:.3});
  assert.deepEqual(writes[0].side_panels.left,writes[0].side_panels.right);
  ctx.syncGlobalAppearance('right',{widget_style:'oled',widget_opacity:.3});
  const right = key=>boxes.sp_right_global.querySelector(key);
  right('[data-scope]').value='right';
  ctx.chooseWidgetOverrides=async conflicts=>[...conflicts.keys()];
  await right('[data-apply]').onclick();
  assert.deepEqual(Object.keys(writes[1].side_panels),['right']);
  assert.deepEqual(writes[1].widgets,{weather:{panel_appearance:{}}});
  delete data.widgets.weather.panel_appearance;
  ctx.chooseWidgetOverrides=async()=>{throw new Error('No hay conflictos');};
  await right('[data-apply]').onclick();
  assert.deepEqual(writes[2].widgets,{});
});

test('renaming keeps the selected item id while the dialog is open', async () => {
  let payload;
  const ctx={currentConfig:{items:[{id:'one',name:'Uno'},{id:'two',name:'Dos'}]},
    prompt(){ctx.currentConfig.items.reverse();return 'Nuevo';},
    fetch:async(_,options)=>{payload=JSON.parse(options.body);return {json:async()=>({})};}};
  vm.createContext(ctx);
  vm.runInContext(html.slice(html.indexOf('    async function renameDockItem('),html.indexOf('    async function addSeparator(')),ctx);
  await vm.runInContext('renameDockItem(0)',ctx);
  assert.equal(payload.item_id,'one');
  assert.equal(payload.name,'Nuevo');
});

test('panel settings navigation selects the requested side', () => {
  const left={dataset:{spcard:'left'}},right={dataset:{spcard:'right'}},world={dataset:{wcard:'world_clock'}};
  const ctx={document:{querySelectorAll:selector=>selector.includes('spcard')?[left,right]:[world]}};
  vm.createContext(ctx);
  vm.runInContext(html.slice(html.indexOf('    function requestedSettingsCard('),html.indexOf('    function updateBgColor(')),ctx);
  assert.equal(vm.runInContext("requestedSettingsCard('side-panel-right')",ctx),right);
  assert.equal(vm.runInContext("requestedSettingsCard('side-panel-left')",ctx),left);
  assert.equal(vm.runInContext("requestedSettingsCard('world_clock')",ctx),world);
});

test('panel tabs preserve legacy widgets and move a widget without duplication', async () => {
  const elements=new Map(), saved=[];
  const ctx={crypto:require('node:crypto'), console,
    currentConfig:{side_panels:{right:{enabled:true,widgets:['clock','notes'],act_start_pct:20,act_end_pct:80},left:{enabled:false,widgets:[]}}},
    document:{getElementById(id){if(!elements.has(id))elements.set(id,{textContent:''});return elements.get(id);}},
    renderSidePanelsUI:()=>{}, _syncSidePanelDiagram:()=>{}, _syncSidePanelSummaryBadge:()=>{},syncWidgetSidePanelBadges:()=>{},
    fetch:async (_,options)=>{const payload=JSON.parse(options.body);saved.push(payload);return {ok:true,json:async()=>({})};}};
  vm.createContext(ctx);
  vm.runInContext(html.slice(html.indexOf('    const _spEditingTab ='),html.indexOf('    function ensureSidePanelsScaffold(')),ctx);
  vm.runInContext(html.slice(html.indexOf('    async function updateSidePanel('),html.indexOf('    function _syncSidePanelSummaryBadge(')),ctx);
  await vm.runInContext("addSidePanelTab('right')",ctx);
  const initial=saved[0].settings.tabs;
  assert.deepEqual(initial[0].widgets,['clock','notes']);
  assert.equal(ctx.currentConfig.side_panels.right.act_start_pct,20);
  assert.equal(ctx.currentConfig.side_panels.right.act_end_pct,80);
  assert.ok(initial.every(tab => !('start_pct' in tab) && !('end_pct' in tab)));
  await vm.runInContext("toggleSidePanelWidget('right','clock',true)",ctx);
  const moved=saved[1].settings.tabs;
  assert.deepEqual(moved[0].widgets,['notes']);
  assert.deepEqual(moved[1].widgets,['clock']);
  await vm.runInContext("updateSidePanel('right',{act_start_pct:0,act_end_pct:15})",ctx);
  assert.equal(saved[2].settings.act_start_pct,0);
  assert.equal(saved[2].settings.act_end_pct,15);
  assert.equal(saved[2].settings.tabs,undefined);
  const colors=ctx.currentConfig.side_panels.right.tabs.map(tab=>tab.color);
  await vm.runInContext("updateSidePanel('right',{guide_color:'#123456'})",ctx);
  assert.equal(saved[3].settings.guide_color,'#123456');
  assert.deepEqual(ctx.currentConfig.side_panels.right.tabs.map(tab=>tab.color),colors);
  assert.equal(vm.runInContext("_getSidePanelCfg('right').guide_color",ctx),'#123456');
  await vm.runInContext("setSidePanelHeight('right',40)",ctx);
  assert.equal(saved[4].settings.act_start_pct,0);
  assert.equal(saved[4].settings.act_end_pct,40);
  assert.deepEqual(ctx.currentConfig.side_panels.right.tabs.map(tab=>tab.color),colors);
  let completeFirst, requests=0;
  const first=new Promise(resolve=>{completeFirst=resolve;});
  ctx.fetch=async()=>{requests++;if(requests===1)await first;return {ok:true,json:async()=>({})};};
  const a=vm.runInContext("updateSidePanel('right',{panel_width:350})",ctx);
  const b=vm.runInContext("updateSidePanel('right',{panel_width:400})",ctx);
  await Promise.resolve();
  assert.equal(requests,1);
  completeFirst();
  await Promise.all([a,b]);
  assert.equal(requests,2);
});

function classList() {
  const values = new Set();
  return {
    add(...items) { items.forEach(item => values.add(item)); },
    remove(...items) { items.forEach(item => values.delete(item)); },
    contains(item) { return values.has(item); },
    toggle(item, enabled) { if (enabled) values.add(item); else values.delete(item); }
  };
}

function context() {
  const elements = new Map();
  const element = id => {
    if (!elements.has(id)) elements.set(id, {value:'', checked:false, hidden:false, classList:classList()});
    return elements.get(id);
  };
  element('w_dg_folder_transparency').value = '96';
  element('w_dg_icon_scale').value = '100';
  element('w_dg_outline_enabled').checked = true;
  element('w_dg_outline_color').value = '#7dd3fc';
  element('w_dg_outline_width').value = '1.2';
  element('w_dg_group_bg').value = '#263953';
  const paint = new Proxy({}, {get(target, key) { return target[key] ?? (() => {}); }});
  paint.createLinearGradient = () => ({addColorStop() {}});
  element('dg-folder-preview').getContext = () => paint;
  const styles = ['outline','acrylic','glass','classic'].map(style => ({dataset:{folderStyle:style}, setAttribute() {}}));
  const card = text => ({textContent:text, dataset:{}, hidden:false, parentElement:{closest:() => null}});
  const desktop = [card('Carpetas de los grupos contorno acrílico transparencia'), card('Fondo de escritorio imagen color sólido degradado')];
  const widgets = [card('Reloj y fecha formato de hora')];
  const tabs = [
    {id:'tab-desktop', classList:classList(), querySelectorAll:() => desktop},
    {id:'tab-widgets', classList:classList(), querySelectorAll:() => widgets}
  ];
  tabs.forEach(tab => elements.set(tab.id, tab));
  const buttons = tabs.map(() => ({classList:classList()}));
  const body = {classList:classList()};
  const scroll = {scrollTop:200};
  const saved = [];
  const document = {
    body,
    getElementById:element,
    querySelector(selector) {
      if (selector === '.scroll-area') return scroll;
      return buttons[tabs.findIndex(tab => selector.includes(tab.id.slice(4)))];
    },
    querySelectorAll(selector) {
      return selector === '.tab-content' ? tabs : selector === '.tab-btn' ? buttons : styles;
    }
  };
  const ctx = vm.createContext({document, updateWidget:async (id, settings) => saved.push({id, settings}), runAppSearch() {}});
  vm.runInContext('let _appSearchLoadedOnce = true;', ctx);
  vm.runInContext(source, ctx);
  return {ctx, element, saved, desktop, widgets, tabs, body, scroll};
}

test('folder settings save in order and retain a disabled outline', async () => {
  const {ctx, element, saved} = context();
  vm.runInContext("setGroupFolderStyle('acrylic')", ctx);
  element('w_dg_folder_transparency').value = '100';
  element('w_dg_outline_enabled').checked = false;
  await vm.runInContext('saveGroupFolderAppearance()', ctx);
  assert.equal(saved.length, 2);
  assert.equal(saved[0].settings.group_folder_style, 'acrylic');
  assert.ok(Math.abs(saved[0].settings.group_folder_opacity-.04) < .00001);
  assert.equal(saved[1].settings.group_folder_opacity, 0);
  assert.equal(saved[1].settings.group_outline_enabled, false);
  assert.equal(element('w_dg_outline_color').disabled, true);
  assert.equal(element('w_dg_outline_width').disabled, true);
});

test('the desktop icon scale previews and saves only inside circular groups', async () => {
  const {ctx, element, saved} = context();
  const scales = [];
  element('dg-folder-preview').getContext().scale = (x, y) => scales.push([x, y]);
  vm.runInContext("setGroupFolderStyle('circle')", ctx);
  assert.equal(element('dg-icon-scale-row').hidden, false);
  element('w_dg_icon_scale').value = '150';
  await vm.runInContext('saveGroupFolderAppearance()', ctx);
  assert.equal(element('lbl-dg-icon-scale').textContent, '150 %');
  assert.equal(saved[1].id, 'desktop_groups');
  assert.equal(saved[1].settings.group_icon_scale, 150);
  vm.runInContext("setGroupFolderStyle('classic')", ctx);
  assert.equal(element('dg-icon-scale-row').hidden, true);
  assert.deepEqual(scales, [[1, 1], [1.5, 1.5]]);
});

test('dock folder style and opacity changes share one save queue', async () => {
  const {ctx, saved} = context();
  let finishFirst;
  const firstWrite = new Promise(resolve => { finishFirst = resolve; });
  ctx.fetch = async (_, options) => {
    saved.push(JSON.parse(options.body));
    if (saved.length === 1) await firstWrite;
    return {ok:true};
  };
  ctx.updateLabel = () => {};
  vm.runInContext('let currentConfig = {};', ctx);
  vm.runInContext(html.slice(html.indexOf('    async function saveSettingsPatch('),
    html.indexOf('    function setWidgetsOnDockHover(')), ctx);
  vm.runInContext(html.slice(html.indexOf('    function markDockFolderStyle('),
    html.indexOf('    let _groupFolderStyle =')), ctx);
  const pending = vm.runInContext(
    "setDockFolderStyle('acrylic'); updateSetting('appearance', 'folder_group_opacity', 0.2)", ctx);
  await Promise.resolve();
  assert.deepEqual(saved, [{appearance:{folder_group_style:'acrylic', folder_group_opacity:0.65}}]);
  finishFirst();
  await pending;
  assert.deepEqual(saved[1], {appearance:{folder_group_opacity:0.2}});
});

test('search finds accented settings across categories and clearing restores cards', () => {
  const {ctx, desktop, widgets, tabs, body, scroll} = context();
  vm.runInContext("filterSettings('acrilico transparencia')", ctx);
  assert.equal(desktop[0].hidden, false);
  assert.equal(desktop[1].hidden, true);
  assert.equal(tabs[1].hidden, true);
  assert.equal(body.classList.contains('settings-searching'), true);
  assert.equal(scroll.scrollTop, 0);
  vm.runInContext("filterSettings('degradado')", ctx);
  assert.equal(desktop[1].hidden, false);
  vm.runInContext("filterSettings('')", ctx);
  assert.ok([...desktop, ...widgets].every(card => !card.hidden));
  assert.ok(tabs.every(tab => !tab.hidden));
  assert.equal(body.classList.contains('settings-searching'), false);
});

test('category navigation clears a global search without hiding settings', () => {
  const {ctx, element, tabs, desktop} = context();
  element('settings-filter').value = 'nonexistent';
  vm.runInContext("filterSettings('nonexistent')", ctx);
  assert.equal(element('settings-empty').hidden, false);
  vm.runInContext("switchTab('desktop')", ctx);
  assert.equal(element('settings-filter').value, '');
  assert.equal(element('settings-empty').hidden, true);
  assert.equal(tabs[0].classList.contains('active'), true);
  assert.ok(desktop.every(card => !card.hidden));
});

test('section shortcuts use the heading without action buttons or pin labels', () => {
  const label = {textContent:'Accesos en tu Dockbar'};
  const header = {textContent:'Accesos en tu Dockbar Examinar Archivo Nueva Carpeta Separador Fijada'};
  const card = {
    parentElement:{closest:() => null},
    querySelector(selector) {
      return selector === ':scope > .card-title .card-head-left' ? label : header;
    }
  };
  const buttons = [];
  const jumps = {replaceChildren() {}, append(button) { buttons.push(button); }};
  const tab = {querySelector:() => jumps, querySelectorAll:() => [card]};
  const ctx = vm.createContext({document:{
    querySelectorAll:() => [tab],
    createElement:() => ({addEventListener() {}})
  }});
  vm.runInContext(source, ctx);
  vm.runInContext('initSettingsNavigation()', ctx);
  assert.equal(buttons.length, 1);
  assert.equal(buttons[0].textContent, label.textContent);
});

test('desktop group controls and wallpaper card live in the dedicated section', () => {
  const markup = html.slice(0, html.indexOf('<script'));
  const desktop = markup.slice(markup.indexOf('<div id="tab-desktop"'), markup.indexOf('<!-- TAB 1: GENERAL -->'));
  const ids = [...markup.matchAll(/\bid="([^"]+)"/g)].map(match => match[1]);
  for (const id of ids.filter(id => id.startsWith('w_dg_'))) {
    assert.equal(ids.filter(value => value === id).length, 1, id);
    assert.ok(desktop.includes(`id="${id}"`), id);
  }
  assert.match(desktop, /data-wcard="desktop_wallpaper"/);
  assert.match(markup, /data-tab="desktop"/);
  assert.match(html, /get\('section'\)/);
  for (const script of html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)) new vm.Script(script[1]);
});
