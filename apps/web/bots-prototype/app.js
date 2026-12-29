// Vela Bots prototype. All fixtures, approvals and runs are local to this page.
(() => {
'use strict';
const $ = id => document.getElementById(id);
const msg = $('message'), panel = $('panel');
const esc = value => String(value ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const paths = {
  vela:'M4.2 15.8c-1.5-2.6.2-7.8 2.8-6.4 3.4 1.8 6.4 8.2 10 6.8 2.4-.9 3.6-4.7 2.2-7.2-1.5-2.7-4.8-1-7.4 1.8-2.5 2.7-5.6 8.3-7.6 5Z',
  sparkle:'m10 4 2.2 6 6 2.2-6 2.2-2.2 6-2.2-6-6-2.2 6-2.2zM19 2v6m-3-3h6',
  add:'M5 12h14M12 5v14', new:'M13 5H6a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h10a3 3 0 0 0 3-3v-7M17 4l3 3m-10 8 3-.5 9-9-3-3-9 9z',
  inbox:'M3 14 6 4h12l3 10v5H3zM3 14h5l2 3h4l2-3h5', folder:'M3 6Q3 4 5 4h5l2 3h7q2 0 2 2v9q0 2-2 2H5q-2 0-2-2Z',
  menu:'M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM9 4v16', right:'m9 6 6 6-6 6',left:'m15 6-6 6 6 6',up:'M12 20V4m-7 7 7-7 7 7',
  chat:'M21 11a9 8 0 1 1-17 4l-1 6 6-2a9 8 0 0 0 12-8Z',close:'m6 6 12 12M6 18 18 6',hash:'M5 9h15M4 15h15M10 3 7 21M17 3l-3 18',
  people:'M15 20v-1a6 5 0 0 0-12 0v1M13 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM17 4q6 3 0 7M17 14q5 1 4 6',
  settings:'M4 6h9m4 0h3M4 12h3m4 0h9M4 18h9m4 0h3M17 6a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM11 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM17 18a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z',
  check:'m5 12 4 4 10-10',file:'M5 3h9l5 5v13H5ZM14 3v5h5M9 12h6m-6 4h5', at:'M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0Zm0-4v6q0 4 4 1a9 9 0 1 0-4 5', clock:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 7v5l3 2',
  shield:'m12 3 8 3v5q0 6-8 10-8-4-8-10V6ZM9 12l2 2 4-4'
};
const icon = (name,size=16) => `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${name==='vela'?2.2:1.7}" stroke-linecap="round" stroke-linejoin="round"><path d="${paths[name]}"/></svg>`;
const btn = (action,body,cls='flat',title='') => `<button type="button" data-action="${esc(action)}" class="${cls}" ${title?`aria-label="${esc(title)}" title="${esc(title)}"`:''}>${body}</button>`;
const ib = (action,symbol,title) => btn(action,icon(symbol,17),'icon',title);
const txt = (value,cls='') => `<span class="grow clip ${cls}">${esc(value)}</span>`;
const projects = ['Vela','Notes','独立会话'];
const layouts = {AB:'侧栏 + 输入框',A:'侧栏常驻',B:'输入框优先',C:'成员名册'};
const modes = ['负责人统筹','独立并行','直接委派'];
const select = (id,options,chosen,label) => `<select id="${id}" aria-label="${label}">${options.map(x=>`<option ${x===chosen?'selected':''}>${esc(x)}</option>`).join('')}</select>`;
const bots = [ ['Matcha','拆解需求，协调开发与验收。'],['Katsu','实现功能，整理代码改动。'],['Daifuku','审查变更，优先查找回归风险。'],['Gyoza','设计边界用例，核对测试证据。'] ].map(([name,role],i)=>({id:name.toLowerCase(),name,role,icon:name.toLowerCase(),model:['跟随会话','GPT-5.4','Claude Sonnet 4.6','跟随会话'][i],permission:i===1?'操作前询问':'仅讨论',enabled:true,memory:true,notes:{Vela:i===2?'审查时先列复现步骤和影响范围。':''},routine:{enabled:false,time:'09:00',project:'Vela',prompt:'汇总需要我处理的事项'},history:[]}));
const bot = id => bots.find(b=>b.id===id);
const av = (id,size=27) => bot(id)?window.botAvatar(bot(id).icon,size):icon('vela',size);
const name = id => bot(id)?.name || 'Vela';
const stack = ids => `<span class="stack">${ids.slice(0,5).map(id=>av(id,26)).join('')}</span>`;
let variant = new URLSearchParams(location.search).get('variant');
if(!Object.hasOwn(layouts,variant)) variant='AB';
let project='Vela', screen='', agents=false, seq=0, noticeTimer, pickerIndex=0, composing=false, focusReturn=null;
const threads = [], runs = new Map();
function makeThread(type,title,scope,ids=[],messages=[]){
  const t={id:`t${++seq}`,type,title,scope,ids,messages,draft:'',to:[],mode:modes[0],unread:false,pendingInvalid:false,sendMode:''};
  threads.push(t);return t;
}
const room = makeThread('room','AI 软件工厂','Vela',bots.map(b=>b.id),[
  {user:true,text:'登录页偶尔会发出两次请求。帮我定位原因，先别改代码。'},
  {from:'matcha',time:'16:08',text:'Katsu 找到了触发条件。Daifuku 和 Gyoza 分别核对了代码和复现步骤。',trace:true},
  {from:'daifuku',time:'16:10',text:'按下回车时，表单提交和按键监听都调用了登录方法。建议只保留表单提交。',diff:true},
  {from:'matcha',time:'16:11',text:'建议先补一条回归测试，再移除重复监听。要把修改交给 Katsu 吗？',suggest:true}
]);
const chat = makeThread('chat','登录页重复提交','Vela',[],[
  {user:true,text:'登录按钮点一次，有时会发出两次请求。'},
  {text:'鼠标点击只触发一次。用回车提交时，两个事件会先后调用同一个方法。',diff:true},
  {text:'可以请 Daifuku 独立审查这份改动。',review:true}
]);
makeThread('chat','整理发布说明','Notes',[],[{user:true,text:'帮我整理这次发布的改动。'},{text:'这里是普通文件夹。可以直接讨论文档，也可以选择 Bot 一起整理。'}]);
function current(){return threads.find(t=>t.id===screen)}
const title = t=>t.type==='dm'?name(t.ids[0]):t.title;
const pending = r=>r.status==='wait'||r.status==='busy';
const allRuns = ()=>Array.from(runs.values()).reverse();
const waiting = ()=>allRuns().filter(r=>r.status==='wait');
const active = id=>allRuns().some(r=>pending(r)&&r.ids.includes(id));
const roomPending = t=>t?.type==='room'&&allRuns().some(r=>pending(r)&&r.t.id===t.id);
function rememberFocus(){focusReturn=document.activeElement instanceof HTMLElement?document.activeElement:null}
function restoreFocus(){
  const el=focusReturn;focusReturn=null;
  if(el&&el.isConnected&&!el.disabled&&el.getClientRects().length){el.focus();return}
  if(!$('footer').hidden&&!msg.disabled)msg.focus();
}
function syncRoomStop(){const t=current();if(t?.type==='room'&&!!$('header').querySelector('[data-action="stopAll"]')!==roomPending(t))head(t)}
function notice(text){$('notice').textContent=text;$('notice').hidden=false;clearTimeout(noticeTimer);noticeTimer=setTimeout(()=>$('notice').hidden=true,2900)}
function navRow(key,symbol,label,extra=''){
  return btn(`go:${key}`,symbol+txt(label)+extra,`row ${screen===key?'on':''}`);
}
function navBot(b){
  const dm=threads.find(t=>t.type==='dm'&&t.scope===project&&t.ids[0]===b.id);
  return btn('dm:'+b.id,av(b.id,25)+txt(b.name)+(!b.enabled?'<small>已暂停</small>':active(b.id)?'<small>处理中</small>':dm?.unread?'<i class="dot unread"></i>':''),`row ${dm?.id===screen?'on':''}`);
}
const label = (text,action='')=>`<div class="label">${esc(text)}${action}</div>`;
function taskRow(r){return btn('run:'+r.id,av(r.ids[0],23)+`<span class="grow clip">${esc(r.text)}<small class="clip">${esc(r.t.scope)} · ${esc(name(r.ids[0]))} · ${statusText[r.status]}</small></span>`,'row')}
function renderNav(){
  const n=waiting().length, badge=n?`<span class="badge">${n}</span>`:'';
  const nav=$('nav'), activeFocus=nav.contains(document.activeElement)?document.activeElement?.dataset?.action:null;
  const old=nav.querySelector('.list')?.scrollTop||0;
  const items=type=>threads.filter(t=>t.type===type&&t.scope===project).reverse().map(t=>navRow(t.id,icon(type==='room'?'hash':'chat'),t.title,t.unread?'<i class="dot unread"></i>':'')).join('');
  const add=ib('create','add','创建 Bot');
  const layoutA=label('Bots',add)+bots.map(navBot).join('');
  const layoutC=navRow('directory',icon('people'),'成员名册',`<small>${bots.length}</small>`);
  const groups=[['需要你',waiting()],['进行中',allRuns().filter(r=>r.status==='busy')],['最近完成',allRuns().filter(r=>!pending(r))]];
  const monitor=groups.map(([heading,list])=>label(heading)+ (list.map(taskRow).join('')||'<div class="empty">暂无任务</div>')).join('');
  nav.innerHTML=`<div class="seg">${btn('normal',icon('vela',17)+'Vela',agents?'':'on')}${btn('agents',icon('sparkle',14)+'Agents'+badge,agents?'on':'')}</div>
  <div>${btn('new',icon('new',17)+'新对话','row')}${btn('inbox',icon('inbox',17)+txt('收件箱')+badge,'row')}</div>
  <div class="list">${agents?monitor:`${variant==='A'||variant==='AB'?layoutA:variant==='C'?layoutC:''}${label('协作空间',ib('room','add','创建协作空间'))}${items('room')}${label('当前对话')}${items('chat')||'<div class="empty">还没有普通对话</div>'}`}</div>
  <div class="navfoot"><div class="row">${icon('folder')}${select('scope',projects,project,'切换工作目录')}</div><div class="sub">${project==='Vela'?'Git · main':project==='Notes'?'普通文件夹':'专属工作目录'}</div></div>`;
  nav.querySelector('.list').scrollTop=old;
  if(activeFocus){
    const next=Array.from(nav.querySelectorAll('button[data-action]')).find(b=>b.dataset.action===activeFocus);
    if(next&&!next.disabled)next.focus();
  }
}
const statusText={wait:'待确认',busy:'处理中',done:'已完成',stop:'已停止',denied:'已拒绝'};
function head(t){
  const dm=t?.type==='dm',group=t?.type==='room',b=dm?bot(t.ids[0]):null;
  const sub=b?(b.enabled?b.role:'已暂停，可在设置中启用'):group?`${t.ids.length} 位成员 · ${t.mode}`:t?'普通对话':'选择成员开始私聊，或调整工作偏好';
  $('header').innerHTML=ib('sidebar','menu','切换侧栏')+`<div class="identity">${dm?av(b.id,35):group?icon('hash',19):''}<div class="grow"><h1 class="clip">${esc(t?title(t):'Bots')}</h1><div class="sub clip">${esc(sub)}</div></div></div><span class="path">${icon('folder',14)} ${project}</span>`+
  (group&&roomPending(t)?btn('stopAll',icon('close',14)+'停止全部','soft','停止当前房间所有未完成运行'):'')+
  (dm?btn('edit:'+b.id,icon('settings')+'设置','flat'):group?btn('members',stack(t.ids)+icon('settings'),'flat','管理成员'):btn('create',icon('add')+'创建 Bot','flat'));
}
const trace = `<details open><summary><span class="chev">${icon('right',13)}</span>3 项检查已完成</summary><div class="trace">${['定位重复请求','检查事件绑定','复现回车提交'].map((s,i)=>`<div class="row">${av(bots[i+1].id,21)}<b>${esc(bots[i+1].name)}</b>${txt(s)}<i class="ok">${icon('check')}</i></div>`).join('')}</div></details>`;
const diff = `<div class="review"><div class="file">${icon('file')}${txt('src / LoginForm.tsx')}<span class="ok">+1</span><span style="color:#be123c">−1</span></div><div class="code"><div class="minus">− &lt;form onSubmit={login} onKeyDown={onEnter}&gt;</div><div class="plus">+ &lt;form onSubmit={login}&gt;</div></div></div>`;
function author(id,time){return `<div class="by">${av(id,31)}<b class="clip">${esc(name(id))}</b><small>${esc(time||'')}</small></div>`}
function message(m){
  if(m.run)return renderRun(runs.get(m.run));
  if(m.user)return `<article class="mine"><p>${esc(m.text)}</p></article>`;
  return `<article>${author(m.from,m.time)}<div class="body"><p>${esc(m.text)}</p>${m.trace?trace:''}${m.diff?diff:''}${m.suggest?`<div class="actions">${btn('suggest:katsu','交给 '+name('katsu'),'soft')}${btn('suggest:gyoza','先看测试方案')}</div>`:''}${m.review?`<div class="actions">${btn('suggest:daifuku','请 '+name('daifuku')+' 审查','soft')}</div>`:''}</div></article>`;
}
function directory(){return `<div class="identity"><h2 class="grow">我的成员</h2><small>${bots.filter(b=>b.enabled).length} 位可用</small></div>`+bots.map(b=>`<div class="directory">${av(b.id,48)}<button class="grow" data-action="dm:${esc(b.id)}"><b class="clip">${esc(b.name)}</b><p>${esc(b.role)}</p></button><span class="sub">${esc(b.enabled?b.permission:'已暂停')}</span>${btn('dm:'+b.id,'私聊','soft')}${ib('edit:'+b.id,'settings','设置 '+b.name)}</div>`).join('')}
function blank(t){const b=t.type==='dm'?bot(t.ids[0]):null;return `<div class="welcome">${b?av(b.id,72):t.type==='room'?stack(t.ids):icon('vela',44)}<h2>${esc(b?b.name:t.type==='room'?t.title:'新对话')}</h2><p>${esc(b?b.role:`当前工作目录为${project}。`)}${b?.memory&&b.notes[project]?'<br>已启用当前项目的记忆。':''}</p><div class="actions">${b?btn('edit:'+b.id,'查看设置','soft'):btn('mention','选择 Bot','soft')}</div></div>`}
function feed(bottom=false){const t=current();$('feed').innerHTML=t?t.messages.length?t.messages.map(message).join(''):blank(t):directory();if(bottom)$('scroll').scrollTop=$('scroll').scrollHeight}
const quickbar = () => `<span id="quickbar" aria-label="快速选择 Bot">${bots.filter(b=>b.enabled).map(b=>btn('quick:'+b.id,av(b.id,26),'','快捷委派给 '+b.name)).join('')}</span>`;
function tools(){
  const t=current();if(!t)return;
  const dm=t.type==='dm'?bot(t.ids[0]):null;
  $('target').innerHTML=t.to.map(id=>btn('remove:'+id,av(id,20)+txt('@'+name(id))+icon('close',13),'','取消委派给 '+name(id))).join('');
  const discovery=variant==='AB'?quickbar():variant==='B'?btn('go:directory',stack(bots.map(b=>b.id)),'flat','打开成员名册'):'';
  $('tools').innerHTML=(dm?`<span class="flat">${icon('shield')}${esc(dm.permission)}</span><small class="optional">${esc(dm.model)}</small>`:btn('mention',icon('at',17)+(variant==='B'||variant==='AB'?'选择 Bot':'提及'),'flat')+(t.type==='room'?select('mode',modes,t.mode,'协作方式'):'')+discovery)+`<span class="grow"></span>`+btn('send',icon('up',19),'solid send','发送');
  msg.disabled=!!dm&&!dm.enabled;msg.placeholder=msg.disabled?'已暂停，请先在设置中启用':dm?`给 ${dm.name} 发消息`:t.to.length?'描述要委派的任务':t.type==='room'?'给协作空间发消息，或 @ 指定成员':'发送消息，输入 @ 选择 Bot';enableSend();
}
function enableSend(){const send=$('tools').querySelector('.send');if(send)send.disabled=msg.disabled||!msg.value.trim()}
function draw(){
  hidePicker();renderNav();const t=current();head(t);$('footer').hidden=!t;msg.value=t?.draft||'';tools();feed(true);
  $('switch').innerHTML=ib('prev','left','上一个方案')+`<span>模拟 · ${variant} ${layouts[variant]}</span>`+ib('next','right','下一个方案');
}
function setBackgroundInert(on){document.querySelector('main').inert=on;$('switch').inert=on}
function closeDrawer(restore=false){
  const wasOpen=$('shell').classList.contains('show');
  $('shell').classList.remove('show');setBackgroundInert(false);
  if(restore&&wasOpen)$('header')?.querySelector('[data-action="sidebar"]')?.focus();
}
function openDrawer(){
  $('shell').classList.add('show');setBackgroundInert(true);
  $('nav').querySelector('button:not(:disabled),select:not(:disabled),input:not(:disabled)')?.focus();
}
function go(id){screen=id;const t=current();if(t){project=t.scope;t.unread=false}closeDrawer();draw()}
function openDm(id){let t=threads.find(t=>t.type==='dm'&&t.scope===project&&t.ids[0]===id);if(!t)t=makeThread('dm','',project,[id]);agents=false;go(t.id);msg.focus()}
function layout(key){variant=key;agents=false;try{const url=new URL(location.href);url.searchParams.set('variant',key);history.replaceState(null,'',url)}catch{location.hash=key}go(key==='C'?'directory':key==='A'||key==='AB'?room.id:chat.id);if(key==='AB'&&!msg.disabled)msg.focus()}
function cycle(delta){const keys=Object.keys(layouts);layout(keys[(keys.indexOf(variant)+delta+keys.length)%keys.length])}
function showPanel(title,body){rememberFocus();panel.innerHTML=`<div class="identity"><h2 class="grow" id="panelTitle">${esc(title)}</h2>${ib('dismiss','close','关闭')}</div>${body}`;panel.showModal()}
function members(edit){
  const t=current(),ids=edit?t.ids:bots.filter(b=>b.enabled).map(b=>b.id);
  showPanel(edit?'管理协作空间':'创建协作空间',`<input type="text" id="roomName" maxlength="45" placeholder="空间名称" aria-label="空间名称" value="${edit?esc(t.title):''}"><p class="sub">${project} · 负责人统筹时由首位可用成员汇总</p>`+bots.map(b=>`<label class="row"><input type="checkbox" value="${esc(b.id)}" ${ids.includes(b.id)?'checked':''}>${av(b.id)}${txt(b.name)}${b.enabled?'':'<small>已暂停</small>'}</label>`).join('')+`<div class="actions"><small id="roomError" class="grow warn"></small>${btn(edit?'saveRoom':'createRoom',edit?'保存':'创建','solid')}</div>`);
}
function saveRoom(edit){const val=$('roomName').value.trim(),ids=Array.from(panel.querySelectorAll('input:checked'),n=>n.value);if(!val||!ids.length){$('roomError').textContent='请填写空间名称并选择成员';return}const t=edit?current():makeThread('room',val,project,ids);t.title=val;t.ids=ids;const kept=t.to.filter(id=>ids.includes(id));if(t.to.length&&kept.length!==t.to.length){t.to=[];t.pendingInvalid=true;notice('原接收者已离开，请重新选择')}else t.to=kept;focusReturn=msg;panel.close();agents=false;go(t.id)}
function configure(id){
  rememberFocus();hidePicker();const dialog=window.openBotSettings({bot:bot(id)||null,bots,project,onSave:b=>{
    const idx=bots.findIndex(x=>x.id===b.id);if(idx<0)bots.push(b);else bots[idx]=b;
    if(!b.enabled)allRuns().filter(r=>pending(r)&&r.ids.includes(b.id)).forEach(r=>finish(r,'stop'));
    closeDrawer();if(idx<0)openDm(b.id);else draw();notice(idx<0?'已创建 '+b.name:'已保存设置');
  }});
  if(dialog?.addEventListener)dialog.addEventListener('close',restoreFocus,{once:true});
}
// Only an explicit picker or avatar-bar selection creates a structured recipient.
let choices=[],typed=false;
function hidePicker(){$('picker').hidden=true;choices=[];typed=false;msg.setAttribute('aria-expanded','false');msg.removeAttribute('aria-activedescendant')}
const eligibleBots = t=>bots.filter(b=>b.enabled&&!t.to.includes(b.id)&&(t.type!=='room'||t.ids.includes(b.id)));
function showPicker(query='',fromText=false){
  const t=current();if(!t||t.type==='dm')return;
  typed=fromText;choices=eligibleBots(t).filter(b=>b.name.toLowerCase().includes(query.toLowerCase()));
  if(fromText&&!choices.length){hidePicker();return}
  pickerIndex=0;$('picker').hidden=false;msg.setAttribute('aria-expanded','true');renderPicker();
}
function renderPicker(){
  const options=choices.map((b,i)=>`<button type="button" id="pick-${esc(b.id)}" role="option" aria-selected="${i===pickerIndex?'true':'false'}" data-action="pick:${esc(b.id)}" class="${i===pickerIndex?'row on':'row'}">${av(b.id,29)}<span class="grow clip">${esc(b.name)}<small class="clip">${esc(b.role)}</small></span></button>`).join('');
  $('picker').innerHTML=label('选择要委派的成员')+`<div role="listbox" aria-label="选择要委派的成员">${options}</div>`+(current().type==='room'?btn('members',icon('people')+'管理成员','row'):btn('create',icon('add')+'创建 Bot','row'));
  const active=choices[pickerIndex];
  if(active)msg.setAttribute('aria-activedescendant','pick-'+active.id);else msg.removeAttribute('aria-activedescendant');
}
function pick(id,quick=false){
  const t=current();if(!t||t.type==='dm')return;
  if(!quick&&!choices.some(b=>b.id===id))return;
  if(quick&&!eligibleBots(t).some(b=>b.id===id))return;
  if(typed&&!quick)msg.value=msg.value.replace(/@[^\s@]*$/u,'');
  t.draft=msg.value;t.to.push(id);if(t.to.length)t.pendingInvalid=false;hidePicker();tools();msg.focus();
}
function input(){const t=current();if(!t)return;t.draft=msg.value;if(!t.draft.trim()){t.pendingInvalid=false;t.sendMode=''}enableSend();if(composing)return;const match=msg.value.match(/(?:^|\s)@([^\s@]*)$/u);if(match&&msg.selectionStart===msg.value.length)showPicker(match[1],true);else hidePicker()}
function syncPickerCursor(){
  if($('picker').hidden||!typed)return;
  const match=msg.value.match(/(?:^|\s)@([^\s@]*)$/u);
  if(!match||msg.selectionStart!==msg.value.length||msg.selectionEnd!==msg.value.length)hidePicker();
}
msg.addEventListener('input',input);msg.addEventListener('keyup',syncPickerCursor);msg.addEventListener('click',syncPickerCursor);
msg.oncompositionstart=()=>{composing=true;hidePicker()};msg.oncompositionend=()=>{composing=false;input()};
msg.onkeydown=e=>{
  if(e.isComposing||e.keyCode===229||composing)return;
  if(!$('picker').hidden){
    if(e.key==='Escape'){e.preventDefault();hidePicker();return}
    if(choices.length&&['ArrowDown','ArrowUp'].includes(e.key)){e.preventDefault();pickerIndex=(pickerIndex+(e.key==='ArrowDown'?1:-1)+choices.length)%choices.length;renderPicker();$('picker').querySelector('.on').scrollIntoView({block:'nearest'});return}
    if(e.key==='Enter'&&!e.shiftKey){e.preventDefault();if(!e.repeat&&choices.length)pick(choices[pickerIndex].id);return}
  }
  if(e.key==='Enter'&&!e.shiftKey){e.preventDefault();if(!e.repeat)send()}
};
function renderRun(r){
  const lead=r.ids[0], title=r.mode==='负责人统筹'?name(lead)+' 汇总':r.mode;
  const details=r.ids.map(id=>`<div class="row">${av(id,21)}${txt(name(id))}<small>${statusText[r.status]}</small></div>`).join('');
  const work=r.ids.length>1?`<details><summary><span class="chev">${icon('right',13)}</span>${esc(title)} · ${r.ids.length} 位成员</summary><div class="trace">${details}</div></details>`:'';
  const buttons = (a,text,c='flat')=>btn(a+':'+r.id,text,c);
  let body='';
  if(r.status==='wait')body=`<p>需要你确认${r.diff?'发送当前变更':'模拟执行操作'}。</p><div class="quote">${r.t.scope} · ${esc(r.names.join('、'))}<br>${r.diff?'LoginForm.tsx 与 AGENTS.md · 快照 '+r.id+' · 禁用工具':'仅限本次请求 · '+esc(r.text)}</div><div class="actions">${buttons('allow','仅允许一次','solid')}${buttons('deny','拒绝')}${buttons('stop','停止')}</div>`;
  if(r.status==='busy')body=`<div class="actions">${icon('clock')} ${r.diff?'正在检查快照':r.mode==='独立并行'?'成员正在独立回应':'正在处理'}… ${buttons('stop','停止','soft')}</div>`;
  if(r.status==='stop'||r.status==='denied')body=`<p class="sub">${r.status==='stop'?'你已停止这次委派。':'你拒绝了本次请求，操作未执行。'}</p><div class="actions">${buttons('retry','重新委派','soft')}</div>`;
  if(r.status==='done'){
    body=r.answers.map((s,i)=>`<p>${r.mode==='独立并行'?`<b>${esc(r.names[i])}</b>　`:''}${esc(s)}</p>`).join('');
    if(r.diff)body+=diff+`<small>审查快照 ${r.id} · 无工具</small>`;
    body+=`<div class="actions">${buttons('quote','引用结果')}${buttons('more','运行详情')}</div>`;
  }
  return `<article id="${r.id}">${author(lead,r.names.length>1?'协作空间':r.diff?'变更预审':r.t.type==='dm'?'私聊':'委派')}
  <div class="body">${work}${body}</div></article>`;
}
function answer(r,id){
  if(r.diff)return '确认回车会触发两次登录。移除按键监听后，还需要验证输入法选词不会触发提交。';
  if(/记忆|记得/.test(r.text))return r.memory[id]?'在这个工作目录里，你确认过的偏好是“'+r.memory[id]+'”。':'当前工作目录没有可用的 Bot 记忆。';
  if(r.t.scope==='Notes')return '建议先按功能、修复和已知问题整理发布说明。这个文件夹没有 Git 记录，可以直接提供要整理的内容。';
  if(/登录|回车|监听|提交|测试|修改|代码|审查/.test(r.text)&&r.t.scope==='Vela')return ({matcha:'建议先复现回车重复提交，再交给开发修改，最后独立验证。',katsu:'拟移除 onKeyDown 里的重复调用，保留表单提交，并对请求进行中的重复点击加锁。',daifuku:'请核对 onSubmit 和 onKeyDown 是否都调用了登录方法。',gyoza:'建议覆盖鼠标点击、回车、中文选词、弱网下连续点击四种情况。每次有效提交只允许一个请求。'})[id]||'已收到这项请求。演示环境不会更改文件。';
  return `已收到“${r.text.slice(0,52)}${r.text.length>52?'…':''}”。这是 ${r.t.scope} 下的模拟回复，未调用模型。`;
}
function update(r){
  if(screen===r.t.id){const sc=$('scroll'),follow=sc.scrollHeight-sc.scrollTop-sc.clientHeight<95;feed(follow)}else r.t.unread=true;
  syncRoomStop();renderNav();
}
function finish(r,status){
  if(!pending(r))return;
  clearTimeout(r.timer);r.status=status;
  if(status==='done'){
    r.answers=r.ids.map(id=>answer(r,id));
    if(r.mode==='负责人统筹'&&r.ids.length>1){r.answers=[`${r.names[0]} 的判断：${r.answers[0]}\n已收齐 ${r.ids.length-1} 位成员的意见：\n`+r.answers.slice(1).map((s,i)=>r.names[i+1]+' · '+s).join('\n')]}
  }
  update(r);
}
function start(r){if(!pending(r))return;r.status='busy';update(r);r.timer=setTimeout(()=>finish(r,'done'),2600)}
function send(){
  const t=current(),text=msg.value.trim();if(!t||!text||composing||msg.disabled)return;
  if(t.pendingInvalid){if(!t.to.length)return notice('原接收者已离开，请重新选择');t.pendingInvalid=false}
  const forced=t.sendMode||'';t.sendMode='';
  const ids=t.to.length?[...new Set(t.to)]:t.ids.filter(id=>bot(id)?.enabled);
  if(t.type!=='chat'&&!ids.length)return notice('当前没有可用成员');
  if(ids.some(id=>!bot(id)?.enabled))return notice('请移除已暂停的成员');
  if(!forced&&t.type==='room'&&t.mode==='直接委派'&&t.to.length!==1)return notice('请先用 @ 选择一位成员');
  const mode=forced||(t.type==='room'?t.mode:ids.length<2?'直接委派':'独立并行');
  const group=ids.slice().sort().join('|');
  if(allRuns().some(r=>pending(r)&&r.t===t&&r.text===text&&r.ids.slice().sort().join('|')===group)){msg.focus();return notice('这条任务已在运行中，请勿重复派工')}
  t.messages.push({user:true,text:(t.to.length?t.to.map(id=>'@'+name(id)).join(' ')+'  ':'')+text});
  if(t.type==='chat'&&t.title==='新对话')t.title=text.slice(0,24);
  t.draft='';t.to=[];msg.value='';hidePicker();tools();
  if(!ids.length){t.messages.push({text:'消息留在当前对话。需要协助时，可以用 @ 选择一位成员。'});draw()}
  else {
    const review=t.scope==='Vela'&&ids.length===1&&ids[0]==='daifuku'&&/审查|变更|改动|diff/i.test(text);
    const needs=review||ids.some(id=>bot(id).permission==='操作前询问')&&/运行|执行|修改|写入|删除|修复|提交|部署/.test(text);
    const r={id:`r${++seq}`,t,ids,names:ids.map(name),mode,text,diff:review,status:needs?'wait':'busy',memory:Object.fromEntries(ids.map(id=>[id,bot(id).memory?bot(id).notes[t.scope]:'']))};
    runs.set(r.id,r);t.messages.push({run:r.id});if(!needs)start(r);syncRoomStop();renderNav();feed(true);
  }
  msg.focus();
}
function setDraft(text,ids=[],mode=''){const t=current();if(t.draft.trim()||t.to.length)return notice('请先处理当前草稿');t.to=t.type==='dm'?[]:ids;if(t.to.length)t.pendingInvalid=false;t.draft=text;msg.value=text;t.sendMode=mode;tools();msg.focus()}
function changeScope(value){const t=current();project=value;if(t?.type==='dm')openDm(t.ids[0]);else if(!t)go('directory');else go((threads.find(x=>x.type==='chat'&&x.scope===value)||makeThread('chat','新对话',value)).id)}
function jump(r){if(panel.open)panel.close();go(r.t.id);$(r.id).scrollIntoView({block:'center'})}
function act(action){
  const [key,id]=action.split(':'),t=current(),r=runs.get(id);
  switch(key){
    case 'normal':case 'agents':agents=key==='agents';renderNav();break;
    case 'sidebar':if(matchMedia('(max-width:800px)').matches){$('shell').classList.contains('show')?closeDrawer(true):openDrawer()}else $('shell').classList.toggle('fold');break;
    case 'prev':case 'next':cycle(key==='prev'?-1:1);break;
    case 'go':go(id);break;
    case 'dm':openDm(id);break;
    case 'new':agents=false;go(makeThread('chat','新对话',project).id);msg.focus();break;
    case 'create':case 'edit':configure(id);break;
    case 'room':case 'members':members(key==='members');break;
    case 'saveRoom':case 'createRoom':saveRoom(key==='saveRoom');break;
    case 'dismiss':panel.close();break;
    case 'inbox':showPanel('收件箱',waiting().map(taskRow).join('')||'<p class="empty">暂时没有需要你处理的事项。</p>');break;
    case 'run':jump(r);break;
    case 'mention':if($('picker').hidden){showPicker();msg.focus()}else hidePicker();break;
    case 'pick':pick(id);break;
    case 'quick':pick(id,true);break;
    case 'remove':t.to=t.to.filter(x=>x!==id);if(t.to.length)t.pendingInvalid=false;tools();msg.focus();break;
    case 'send':send();break;
    case 'suggest':if(t.type==='room'&&!t.ids.includes(id))return notice('这位成员已离开协作空间');setDraft({katsu:'请修改登录逻辑并补上回归测试。',gyoza:'给我一份登录页的测试方案。',daifuku:'审查当前改动，看看有没有回归风险。'}[id],[id]);break;
    case 'stopAll':{
      if(t?.type==='room'){
        const list=allRuns().filter(x=>pending(x)&&x.t.id===t.id);
        if(list.length){list.forEach(x=>finish(x,'stop'));msg.focus()}
      }
      break;
    }
    case 'allow':if(r.status==='wait'){if(r.t.type==='room'&&(r.ids.some(x=>!r.t.ids.includes(x))||r.ids.some(x=>!bot(x)?.enabled))){finish(r,'stop');notice('成员已变化，本次审批已失效，请重新委派')}else start(r)}break;
    case 'stop':case 'deny':finish(r,key==='deny'?'denied':'stop');break;
    case 'retry':if(t.type==='room'&&r.ids.some(x=>!t.ids.includes(x)))return notice('成员列表已变化，请重新选择');setDraft(r.text,r.ids,r.mode);break;
    case 'quote':{
      const lines=r.mode==='独立并行'&&r.ids.length>1?r.ids.map((x,i)=>`> ${name(x)} · ${r.answers[i]??''}`):[`> ${name(r.ids[0])} · ${r.answers[0]??''}`];
      const text=lines.join('\n')+'\n\n';
      const home=t.type==='chat'?t:(threads.find(x=>x.type==='chat'&&x.scope===t.scope)||chat);
      if(home.draft.trim()||home.to.length)return notice('主对话已有草稿，请先处理');
      home.draft=text;home.to=[];
      if(home.id!==screen){go(home.id);msg.value=text;tools();msg.focus();notice('已引用到主对话')}
      else {msg.value=text;tools();msg.focus()}
      break;
    }
    case 'cancelMode':panel.close();msg.focus();break;
    case 'confirmMode':{
      const dest=id;
      if(t?.type==='room'){
        allRuns().filter(x=>pending(x)&&x.t.id===t.id).forEach(x=>finish(x,'stop'));
        t.mode=dest;panel.close();head(t);tools();msg.focus();
      }
      break;
    }
    case 'more':showPanel('运行详情',`<p>${esc(r.names.join('、'))}</p><div class="quote">${esc(r.t.scope)} · ${esc(title(r.t))}<br>${esc(r.mode)} · ${r.id} · 模拟完成</div><p class="actions">${esc(r.text)}</p>`);break;
  }
}
document.addEventListener('click',e=>{const el=e.target.closest('[data-action]');if(!e.target.closest('#picker,#message,[data-action="mention"]'))hidePicker();if(el&&el.closest('#shell,#switch,#panel'))act(el.dataset.action)});
document.addEventListener('change',e=>{
  if(e.target.id==='scope')changeScope(e.target.value);
  if(e.target.id==='mode'){
    const t=current(),pendingCount=t?.type==='room'?allRuns().filter(r=>pending(r)&&r.t.id===t.id).length:0;
    if(pendingCount){
      e.target.value=t.mode;
      showPanel('切换协作方式',`<p>这个房间还有 ${pendingCount} 项未完成运行。切换方式会先停止它们，已产生的结果保留。</p><div class="actions"><span class="grow"></span>${btn('cancelMode','保持当前','soft')}${btn('confirmMode:'+e.target.value,'停止并切换','solid')}</div>`);
      return;
    }
    t.mode=e.target.value;head(t);tools();
  }
});
document.addEventListener('keydown',e=>{
  if(e.defaultPrevented||e.repeat||e.isComposing||e.keyCode===229||e.ctrlKey||e.metaKey||e.altKey||document.querySelector('dialog[open]'))return;
  if($('shell').classList.contains('show')){
    if(e.key==='Tab'){
      const items=Array.from($('nav').querySelectorAll('button:not([disabled]):not([tabindex="-1"]),select:not([disabled]),input:not([disabled])'));
      if(items.length){
        const first=items[0],last=items[items.length-1];
        if(e.shiftKey&&(document.activeElement===first||!items.includes(document.activeElement))){e.preventDefault();last.focus()}
        else if(!e.shiftKey&&(document.activeElement===last||!items.includes(document.activeElement))){e.preventDefault();first.focus()}
      }
      return;
    }
    if(e.key==='Escape'){e.preventDefault();closeDrawer(true);hidePicker();return}
  }
  if(e.target.closest('input,textarea,select,[contenteditable]'))return;
  if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();cycle(e.key==='ArrowRight'?1:-1)}
  if(e.key==='Escape'){closeDrawer();hidePicker()}
});
msg.setAttribute('role','combobox');
msg.setAttribute('aria-autocomplete','list');
msg.setAttribute('aria-controls','picker');
msg.setAttribute('aria-expanded','false');
panel.addEventListener('close',restoreFocus);
layout(variant);
})();
