/* Standalone prototype: Chinese create/edit Bot dialog. No imports, no dependencies. */
(function () {
  'use strict';

  var STYLE_ID = 'bot-config-styles';
  var ICONS = ['matcha', 'katsu', 'daifuku', 'gyoza'];
  var ICON_LABELS = { matcha: '抹茶', katsu: '炸猪排', daifuku: '大福', gyoza: '饺子' };
  var MODELS = ['跟随会话', 'GPT-5.4', 'Claude Sonnet 4.6'];
  var PERMISSIONS = ['仅讨论', '操作前询问'];
  var PROJECTS = ['Vela', 'Notes', '独立会话'];
  var TABS = [
    { id: 'basic', label: '基本' },
    { id: 'memory', label: '记忆' },
    { id: 'routine', label: '定时' }
  ];
  var MAX_HISTORY = 30;

  var QUICK_PRESETS = [
    {
      label: '代码搭档',
      name: '代码搭档',
      icon: 'matcha',
      model: '跟随会话',
      permission: '操作前询问',
      role: '你是我的代码搭档，负责阅读仓库、定位问题并提出最小改动方案。先给结论，再给依据；修改代码前先说明影响范围，不确定时先问我。'
    },
    {
      label: '笔记整理',
      name: '笔记整理',
      icon: 'daifuku',
      model: '跟随会话',
      permission: '仅讨论',
      role: '帮我把零散想法整理成清晰的中文笔记：保留原意，按主题归纳，标出待办和未决问题。不要替我扩写事实。'
    },
    {
      label: '独立顾问',
      name: '独立顾问',
      icon: 'gyoza',
      model: 'Claude Sonnet 4.6',
      permission: '仅讨论',
      role: '在独立会话里陪我梳理决策。每次只问一个关键问题，给两三个可执行的选项和取舍，不替我下结论。'
    }
  ];

  var ROLE_PRESETS = [
    {
      label: '代码协作',
      text: '你是我的开发搭档。先读懂代码再动手，优先最小改动；给出结论、依据和验证方式，涉及文件写入或命令执行前先询问我。'
    },
    {
      label: '资料整理',
      text: '帮我把材料整理成结构化中文笔记，提炼要点与待办，注明来源与不确定之处，不编造内容。'
    },
    {
      label: '简洁讨论',
      text: '用简短、直接的中文和我讨论。先给结论，再给一条理由；需要我决策时列出选项，不擅自执行操作。'
    }
  ];

  var CSS = [
    '.bot-config, .bot-config *, .bot-config *::before, .bot-config *::after { box-sizing: border-box; }',
    '',
    'dialog.bot-config {',
    '  --bc-ink: #1f1e1c;',
    '  --bc-muted: #6b6862;',
    '  --bc-line: #e8e6e1;',
    '  --bc-line-strong: #d8d5ce;',
    '  --bc-bg: #f7f7f6;',
    '  --bc-paper: #ffffff;',
    '  --bc-focus: #8c877e;',
    '  --bc-danger: #be123c;',
    '  width: min(520px, calc(100vw - 32px));',
    '  max-height: min(760px, calc(100vh - 32px));',
    '  margin: auto;',
    '  padding: 0;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 14px;',
    '  background: var(--bc-paper);',
    '  color: var(--bc-ink);',
    '  font-family: "Inter Variable", "Inter", "Microsoft YaHei UI", "Segoe UI Variable", system-ui, sans-serif;',
    '  font-size: 13px;',
    '  line-height: 1.5;',
    '  -webkit-font-smoothing: antialiased;',
    '  box-shadow: 0 24px 60px -14px rgb(31 30 28 / 22%), 0 4px 16px -2px rgb(31 30 28 / 8%), inset 0 1px 0 rgb(255 255 255 / 92%);',
    '  overflow: hidden;',
    '}',
    'dialog.bot-config[open] { display: flex; flex-direction: column; }',
    'dialog.bot-config::backdrop { background: rgb(31 30 28 / 28%); }',
    '.bot-config [hidden] { display: none !important; }',
    '',
    '.bot-config button {',
    '  font-family: inherit;',
    '  font-size: inherit;',
    '  color: inherit;',
    '  background: transparent;',
    '  border: 0;',
    '  cursor: pointer;',
    '  transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;',
    '}',
    '.bot-config button:disabled { cursor: not-allowed; opacity: 0.45; }',
    '.bot-config :is(button, input, textarea, select):focus-visible {',
    '  outline: 2px solid rgb(140 135 126 / 58%);',
    '  outline-offset: 2px;',
    '}',
    '',
    '.bot-config__form { display: flex; flex-direction: column; flex: 1; min-height: 0; }',
    '',
    '.bot-config__header {',
    '  display: flex;',
    '  align-items: center;',
    '  justify-content: space-between;',
    '  gap: 12px;',
    '  padding: 18px 22px 14px;',
    '}',
    '.bot-config__heading { display: flex; align-items: center; gap: 12px; min-width: 0; }',
    '.bot-config__avatar {',
    '  display: flex;',
    '  align-items: center;',
    '  justify-content: center;',
    '  flex: none;',
    '  width: 42px;',
    '  height: 42px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 11px;',
    '  background: var(--bc-bg);',
    '  overflow: hidden;',
    '}',
    '.bot-config__avatar svg { display: block; width: 100%; height: 100%; }',
    '.bot-config__titles { min-width: 0; }',
    '.bot-config__title { margin: 0; font-size: 16px; font-weight: 600; letter-spacing: -0.015em; line-height: 1.3; }',
    '.bot-config__sub { margin: 2px 0 0; font-size: 12px; color: var(--bc-muted); }',
    '.bot-config__close {',
    '  flex: none;',
    '  width: 28px;',
    '  height: 28px;',
    '  border-radius: 7px;',
    '  color: var(--bc-muted);',
    '  font-size: 18px;',
    '  line-height: 1;',
    '}',
    '.bot-config__close:hover { background: var(--bc-bg); color: var(--bc-ink); }',
    '',
    '.bot-config__tabs {',
    '  display: flex;',
    '  gap: 3px;',
    '  margin: 0 22px 14px;',
    '  padding: 3px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 10px;',
    '  background: var(--bc-bg);',
    '}',
    '.bot-config__tab {',
    '  flex: 1;',
    '  padding: 6px 10px;',
    '  border-radius: 7px;',
    '  font-size: 12.5px;',
    '  font-weight: 500;',
    '  color: var(--bc-muted);',
    '}',
    '.bot-config__tab:hover { color: var(--bc-ink); }',
    '.bot-config__tab[aria-selected="true"] {',
    '  background: var(--bc-paper);',
    '  color: var(--bc-ink);',
    '  font-weight: 600;',
    '  box-shadow: 0 1px 2px rgb(31 30 28 / 8%), 0 0 0 0.5px rgb(31 30 28 / 5%);',
    '}',
    '',
    '.bot-config__body { flex: 1; min-height: 0; overflow-y: auto; padding: 0 22px 8px; }',
    '.bot-config__panel { padding-bottom: 14px; }',
    '',
    '.bot-config__field { margin-bottom: 16px; }',
    '.bot-config__label-row { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; margin-bottom: 6px; }',
    '.bot-config__label { font-size: 12.5px; font-weight: 600; letter-spacing: -0.005em; }',
    '.bot-config__hint { font-size: 11.5px; color: var(--bc-muted); }',
    '.bot-config__input, .bot-config__select, .bot-config__textarea {',
    '  display: block;',
    '  width: 100%;',
    '  padding: 8px 10px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 8px;',
    '  background: var(--bc-paper);',
    '  color: var(--bc-ink);',
    '  font-family: inherit;',
    '  font-size: 13px;',
    '  line-height: 1.55;',
    '  appearance: none;',
    '}',
    '.bot-config__input:hover, .bot-config__select:hover, .bot-config__textarea:hover { border-color: var(--bc-line-strong); }',
    '.bot-config__input:focus, .bot-config__select:focus, .bot-config__textarea:focus {',
    '  border-color: var(--bc-focus);',
    '  outline: 2px solid rgb(140 135 126 / 20%);',
    '  outline-offset: 0;',
    '}',
    '.bot-config__select {',
    '  padding-right: 30px;',
    '  background-image: url("data:image/svg+xml,%3Csvg xmlns=\'http://www.w3.org/2000/svg\' width=\'12\' height=\'12\' viewBox=\'0 0 12 12\' fill=\'none\' stroke=\'%236b6862\' stroke-width=\'1.5\' stroke-linecap=\'round\' stroke-linejoin=\'round\'%3E%3Cpath d=\'M3 4.5 6 7.5 9 4.5\'/%3E%3C/svg%3E");',
    '  background-repeat: no-repeat;',
    '  background-position: right 10px center;',
    '}',
    '.bot-config__input[type="time"] { appearance: auto; }',
    '.bot-config__textarea { min-height: 104px; resize: vertical; }',
    '.bot-config__textarea--short { min-height: 72px; }',
    '.bot-config__input::placeholder, .bot-config__textarea::placeholder { color: #9c9890; }',
    '',
    '.bot-config__quick {',
    '  margin-bottom: 16px;',
    '  padding: 12px 13px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 10px;',
    '  background: var(--bc-bg);',
    '}',
    '.bot-config__quick-title { font-size: 12.5px; font-weight: 600; }',
    '.bot-config__quick-sub { margin: 2px 0 10px; font-size: 11.5px; color: var(--bc-muted); }',
    '.bot-config__chips { display: flex; flex-wrap: wrap; gap: 6px; }',
    '.bot-config__chip {',
    '  padding: 4px 10px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 999px;',
    '  background: var(--bc-paper);',
    '  color: var(--bc-muted);',
    '  font-size: 12px;',
    '}',
    '.bot-config__chip:hover { border-color: var(--bc-line-strong); color: var(--bc-ink); }',
    '.bot-config__chips--inline { margin-top: 7px; }',
    '',
    '.bot-config__icons { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; }',
    '.bot-config__icon-btn {',
    '  display: flex;',
    '  flex-direction: column;',
    '  align-items: center;',
    '  gap: 4px;',
    '  padding: 8px 4px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 9px;',
    '  background: var(--bc-paper);',
    '  color: var(--bc-muted);',
    '  font-size: 11.5px;',
    '}',
    '.bot-config__icon-btn:hover { border-color: var(--bc-line-strong); color: var(--bc-ink); }',
    '.bot-config__icon-btn[aria-pressed="true"] {',
    '  border-color: var(--bc-ink);',
    '  background: var(--bc-bg);',
    '  color: var(--bc-ink);',
    '  font-weight: 600;',
    '  box-shadow: inset 0 0 0 0.5px var(--bc-ink);',
    '}',
    '.bot-config__icon-art { display: block; width: 30px; height: 30px; }',
    '.bot-config__icon-art svg { display: block; width: 100%; height: 100%; }',
    '',
    '.bot-config__segment { display: flex; gap: 3px; padding: 3px; border: 1px solid var(--bc-line); border-radius: 9px; background: var(--bc-bg); }',
    '.bot-config__segment-btn { flex: 1; padding: 6px 8px; border-radius: 6px; color: var(--bc-muted); font-size: 12.5px; }',
    '.bot-config__segment-btn:hover { color: var(--bc-ink); }',
    '.bot-config__segment-btn[aria-pressed="true"] {',
    '  background: var(--bc-paper);',
    '  color: var(--bc-ink);',
    '  font-weight: 600;',
    '  box-shadow: 0 1px 2px rgb(31 30 28 / 8%), 0 0 0 0.5px rgb(31 30 28 / 5%);',
    '}',
    '.bot-config__segment-btn--dot::after {',
    '  content: "";',
    '  display: inline-block;',
    '  width: 5px;',
    '  height: 5px;',
    '  margin-left: 5px;',
    '  vertical-align: middle;',
    '  border-radius: 50%;',
    '  background: var(--bc-muted);',
    '}',
    '',
    '.bot-config__row {',
    '  display: flex;',
    '  align-items: center;',
    '  justify-content: space-between;',
    '  gap: 14px;',
    '  padding: 11px 13px;',
    '  border: 1px solid var(--bc-line);',
    '  border-radius: 10px;',
    '  background: var(--bc-bg);',
    '}',
    '.bot-config__row + .bot-config__row { margin-top: 8px; }',
    '.bot-config__row-title { font-size: 12.5px; font-weight: 600; }',
    '.bot-config__row-desc { margin-top: 2px; font-size: 11.5px; color: var(--bc-muted); }',
    '',
    '.bot-config__switch { position: relative; display: inline-flex; flex: none; align-items: center; cursor: pointer; }',
    '.bot-config__switch-input { position: absolute; width: 1px; height: 1px; margin: 0; opacity: 0; }',
    '.bot-config__switch-track {',
    '  position: relative;',
    '  display: block;',
    '  width: 36px;',
    '  height: 21px;',
    '  border: 1px solid var(--bc-line-strong);',
    '  border-radius: 999px;',
    '  background: #dcdad4;',
    '  transition: background-color 140ms ease, border-color 140ms ease;',
    '}',
    '.bot-config__switch-track::after {',
    '  content: "";',
    '  position: absolute;',
    '  top: 2px;',
    '  left: 2px;',
    '  width: 15px;',
    '  height: 15px;',
    '  border-radius: 50%;',
    '  background: var(--bc-paper);',
    '  box-shadow: 0 1px 2px rgb(31 30 28 / 18%);',
    '  transition: transform 140ms ease;',
    '}',
    '.bot-config__switch-input:checked + .bot-config__switch-track { background: var(--bc-ink); border-color: var(--bc-ink); }',
    '.bot-config__switch-input:checked + .bot-config__switch-track::after { transform: translateX(15px); }',
    '.bot-config__switch-input:focus-visible + .bot-config__switch-track { outline: 2px solid rgb(140 135 126 / 58%); outline-offset: 2px; }',
    '',
    '.bot-config__link { padding: 4px 2px; font-size: 12px; color: var(--bc-muted); }',
    '.bot-config__link:hover { color: var(--bc-ink); text-decoration: underline; text-underline-offset: 3px; }',
    '',
    '.bot-config__grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }',
    '.bot-config__divider { height: 1px; margin: 16px 0; border: 0; background: var(--bc-line); }',
    '.bot-config__section-title { margin: 0 0 8px; font-size: 12.5px; font-weight: 600; }',
    '.bot-config__notice { margin: 8px 0 0; font-size: 11.5px; color: var(--bc-muted); }',
    '',
    '.bot-config__history { margin: 0; padding: 0; list-style: none; border: 1px solid var(--bc-line); border-radius: 9px; }',
    '.bot-config__history li { padding: 8px 11px; font-size: 12px; color: var(--bc-ink); overflow-wrap: anywhere; }',
    '.bot-config__history li + li { border-top: 1px solid var(--bc-line); }',
    '.bot-config__empty { padding: 14px 11px; font-size: 12px; color: var(--bc-muted); text-align: center; }',
    '',
    '.bot-config__footer {',
    '  display: flex;',
    '  align-items: center;',
    '  justify-content: space-between;',
    '  gap: 12px;',
    '  padding: 13px 22px;',
    '  border-top: 1px solid var(--bc-line);',
    '  background: var(--bc-bg);',
    '}',
    '.bot-config__error { font-size: 12px; color: var(--bc-danger); }',
    '.bot-config__actions { display: flex; flex: none; gap: 8px; margin-left: auto; }',
    '.bot-config__btn { padding: 7px 14px; border-radius: 8px; font-size: 13px; font-weight: 600; }',
    '.bot-config__btn--secondary { border: 1px solid var(--bc-line); background: var(--bc-paper); color: var(--bc-ink); }',
    '.bot-config__btn--secondary:hover { border-color: var(--bc-line-strong); background: #fafaf9; }',
    '.bot-config__btn--primary { border: 1px solid var(--bc-ink); background: var(--bc-ink); color: var(--bc-paper); }',
    '.bot-config__btn--primary:hover { background: #34322f; border-color: #34322f; }',
    '',
    '@media (max-width: 520px) {',
    '  dialog.bot-config { width: calc(100vw - 16px); max-height: calc(100vh - 16px); border-radius: 12px; }',
    '  .bot-config__header { padding: 14px 16px 12px; }',
    '  .bot-config__tabs { margin: 0 16px 12px; }',
    '  .bot-config__body { padding: 0 16px 6px; }',
    '  .bot-config__footer { padding: 11px 16px; flex-wrap: wrap; }',
    '  .bot-config__avatar { width: 36px; height: 36px; }',
    '  .bot-config__grid { grid-template-columns: 1fr; }',
    '}',
    '@media (max-height: 560px) {',
    '  .bot-config__header { padding-top: 12px; padding-bottom: 10px; }',
    '  .bot-config__tabs { margin-bottom: 10px; }',
    '}',
    '@media (prefers-reduced-motion: reduce) {',
    '  .bot-config button, .bot-config__switch-track, .bot-config__switch-track::after { transition: none; }',
    '}'
  ].join('\n');

  function ensureStyles() {
    if (document.getElementById(STYLE_ID)) return;
    var style = document.createElement('style');
    style.id = STYLE_ID;
    style.textContent = CSS;
    document.head.appendChild(style);
  }

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function asString(value) {
    return typeof value === 'string' ? value : '';
  }

  function asBool(value) {
    return value === true;
  }

  function pick(value, options, fallback) {
    return options.indexOf(value) >= 0 ? value : fallback;
  }

  function cloneNotes(raw) {
    var notes = {};
    if (raw && typeof raw === 'object') {
      Object.keys(raw).forEach(function (key) {
        if (typeof raw[key] === 'string') notes[key] = raw[key];
      });
    }
    return notes;
  }

  function cloneHistory(raw) {
    if (!Array.isArray(raw)) return [];
    return raw.filter(function (item) { return typeof item === 'string'; }).slice(0, MAX_HISTORY);
  }

  function cloneRoutine(raw) {
    var source = raw && typeof raw === 'object' ? raw : {};
    var time = asString(source.time);
    return {
      enabled: asBool(source.enabled),
      time: /^([01]\d|2[0-3]):[0-5]\d$/.test(time) ? time : '09:00',
      prompt: asString(source.prompt),
      project: pick(source.project, PROJECTS, 'Vela')
    };
  }

  function makeId(bots) {
    var used = Object.create(null);
    (Array.isArray(bots) ? bots : []).forEach(function (item) {
      if (item && typeof item.id === 'string') used[item.id] = true;
    });
    var id;
    do {
      id = 'bot-' + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 8);
    } while (used[id]);
    return id;
  }

  function avatarHTML(icon, size) {
    if (ICONS.indexOf(icon) < 0 || typeof window.botAvatar !== 'function') return '';
    var result = window.botAvatar(icon, size);
    return typeof result === 'string' ? result : '';
  }

  function field(labelText, hintText, control) {
    var wrap = el('div', 'bot-config__field');
    var row = el('div', 'bot-config__label-row');
    row.appendChild(el('label', 'bot-config__label', labelText));
    if (hintText) row.appendChild(el('span', 'bot-config__hint', hintText));
    wrap.appendChild(row);
    wrap.appendChild(control);
    return wrap;
  }

  function switchRow(title, desc) {
    var row = el('div', 'bot-config__row');
    var copy = el('div');
    copy.appendChild(el('div', 'bot-config__row-title', title));
    copy.appendChild(el('div', 'bot-config__row-desc', desc));
    var label = el('label', 'bot-config__switch');
    var input = el('input', 'bot-config__switch-input');
    input.type = 'checkbox';
    var track = el('span', 'bot-config__switch-track');
    track.setAttribute('aria-hidden', 'true');
    label.appendChild(input);
    label.appendChild(track);
    row.appendChild(copy);
    row.appendChild(label);
    return { row: row, input: input };
  }

  var activeDialog = null;

  function openBotSettings(options) {
    var config = options && typeof options === 'object' ? options : {};
    var source = config.bot && typeof config.bot === 'object' ? config.bot : null;
    var isNew = !source;
    var defaultProject = pick(config.project, PROJECTS, 'Vela');
    var onSave = typeof config.onSave === 'function' ? config.onSave : null;

    if (activeDialog && activeDialog.isConnected) activeDialog.close();

    var draft = source
      ? {
          id: asString(source.id) || makeId(config.bots),
          name: asString(source.name),
          role: asString(source.role),
          model: pick(source.model, MODELS, '跟随会话'),
          permission: pick(source.permission, PERMISSIONS, '操作前询问'),
          enabled: asBool(source.enabled),
          memory: asBool(source.memory),
          notes: cloneNotes(source.notes),
          icon: pick(source.icon, ICONS, 'matcha'),
          routine: cloneRoutine(source.routine),
          history: cloneHistory(source.history)
        }
      : {
          id: makeId(config.bots),
          name: '',
          role: '',
          model: '跟随会话',
          permission: '操作前询问',
          enabled: true,
          memory: true,
          notes: {},
          icon: 'matcha',
          routine: { enabled: false, time: '09:00', prompt: '', project: defaultProject },
          history: []
        };

    var memoryProject = defaultProject;

    var dialog = el('dialog', 'bot-config');
    dialog.setAttribute('aria-labelledby', 'bot-config-title');
    var form = el('form', 'bot-config__form');
    form.noValidate = true;

    /* Header */
    var header = el('header', 'bot-config__header');
    var heading = el('div', 'bot-config__heading');
    var headerAvatar = el('div', 'bot-config__avatar');
    headerAvatar.setAttribute('aria-hidden', 'true');
    var titles = el('div', 'bot-config__titles');
    var title = el('h2', 'bot-config__title', isNew ? '新建 Bot' : '编辑 Bot');
    title.id = 'bot-config-title';
    var subtitle = el('p', 'bot-config__sub', isNew ? '填名字就能创建，其余随时可改' : '调整指令、记忆与定时行为');
    titles.appendChild(title);
    titles.appendChild(subtitle);
    heading.appendChild(headerAvatar);
    heading.appendChild(titles);
    var closeBtn = el('button', 'bot-config__close', '×');
    closeBtn.type = 'button';
    closeBtn.setAttribute('aria-label', '关闭');
    header.appendChild(heading);
    header.appendChild(closeBtn);
    form.appendChild(header);

    function renderHeaderAvatar() {
      headerAvatar.innerHTML = avatarHTML(draft.icon, 44);
    }

    /* Tabs */
    var tablist = el('div', 'bot-config__tabs');
    tablist.setAttribute('role', 'tablist');
    tablist.setAttribute('aria-label', 'Bot 设置分区');
    var tabButtons = [];
    var panels = {};
    TABS.forEach(function (tab, index) {
      var btn = el('button', 'bot-config__tab', tab.label);
      btn.type = 'button';
      btn.setAttribute('role', 'tab');
      btn.dataset.tab = tab.id;
      btn.setAttribute('aria-selected', index === 0 ? 'true' : 'false');
      btn.tabIndex = index === 0 ? 0 : -1;
      tabButtons.push(btn);
      tablist.appendChild(btn);

      var panel = el('section', 'bot-config__panel');
      panel.dataset.panel = tab.id;
      panel.setAttribute('role', 'tabpanel');
      panel.hidden = index !== 0;
      panels[tab.id] = panel;
    });
    form.appendChild(tablist);

    var body = el('div', 'bot-config__body');
    Object.keys(panels).forEach(function (key) { body.appendChild(panels[key]); });
    form.appendChild(body);

    /* Basic panel */
    var basic = panels.basic;
    var nameInput;
    var roleInput;
    var rolePresets;
    var iconButtons = {};
    var modelSelect;
    var permissionButtons = {};
    var pauseToggle;

    if (isNew) {
      var quick = el('div', 'bot-config__quick');
      quick.appendChild(el('div', 'bot-config__quick-title', '快捷起点'));
      quick.appendChild(el('div', 'bot-config__quick-sub', '选一个模板直接填好，也可以只写名字'));
      var quickChips = el('div', 'bot-config__chips');
      QUICK_PRESETS.forEach(function (preset) {
        var chip = el('button', 'bot-config__chip', preset.label);
        chip.type = 'button';
        chip.addEventListener('click', function () {
          draft.name = preset.name;
          draft.role = preset.role;
          draft.icon = preset.icon;
          draft.model = preset.model;
          draft.permission = preset.permission;
          nameInput.value = draft.name;
          roleInput.value = draft.role;
          modelSelect.value = draft.model;
          renderHeaderAvatar();
          syncIconButtons();
          syncPermissionButtons();
          clearError();
          nameInput.focus();
        });
        quickChips.appendChild(chip);
      });
      quick.appendChild(quickChips);
      basic.appendChild(quick);
    }

    nameInput = el('input', 'bot-config__input');
    nameInput.type = 'text';
    nameInput.maxLength = 40;
    nameInput.placeholder = '例如：代码搭档';
    nameInput.value = draft.name;
    nameInput.setAttribute('aria-label', 'Bot 名称');
    nameInput.addEventListener('input', function () {
      draft.name = nameInput.value;
      clearError();
    });
    basic.appendChild(field('名称', '必填', nameInput));

    var iconGroup = el('div', 'bot-config__icons');
    iconGroup.setAttribute('role', 'group');
    iconGroup.setAttribute('aria-label', '选择头像');
    ICONS.forEach(function (icon) {
      var btn = el('button', 'bot-config__icon-btn');
      btn.type = 'button';
      btn.setAttribute('aria-pressed', 'false');
      var art = el('span', 'bot-config__icon-art');
      art.innerHTML = avatarHTML(icon, 30);
      btn.appendChild(art);
      btn.appendChild(el('span', '', ICON_LABELS[icon] || icon));
      btn.addEventListener('click', function () {
        draft.icon = icon;
        renderHeaderAvatar();
        syncIconButtons();
      });
      iconButtons[icon] = btn;
      iconGroup.appendChild(btn);
    });
    basic.appendChild(field('头像', '', iconGroup));

    function syncIconButtons() {
      ICONS.forEach(function (icon) {
        iconButtons[icon].setAttribute('aria-pressed', draft.icon === icon ? 'true' : 'false');
      });
      renderHeaderAvatar();
    }

    roleInput = el('textarea', 'bot-config__textarea');
    roleInput.maxLength = 4000;
    roleInput.placeholder = '用自然语言描述它该做什么、怎么回复、哪些事要先问你……';
    roleInput.value = draft.role;
    roleInput.setAttribute('aria-label', '角色指令');
    roleInput.addEventListener('input', function () {
      draft.role = roleInput.value;
      clearError();
    });
    var roleWrap = field('角色指令', '支持自然语言', roleInput);
    rolePresets = el('div', 'bot-config__chips bot-config__chips--inline');
    ROLE_PRESETS.forEach(function (preset) {
      var chip = el('button', 'bot-config__chip', '套用「' + preset.label + '」');
      chip.type = 'button';
      chip.addEventListener('click', function () {
        draft.role = preset.text;
        roleInput.value = preset.text;
        clearError();
        roleInput.focus();
      });
      rolePresets.appendChild(chip);
    });
    roleWrap.appendChild(rolePresets);
    basic.appendChild(roleWrap);

    modelSelect = el('select', 'bot-config__select');
    MODELS.forEach(function (model) {
      var option = el('option', '', model);
      option.value = model;
      modelSelect.appendChild(option);
    });
    modelSelect.value = draft.model;
    modelSelect.setAttribute('aria-label', '模型');
    modelSelect.addEventListener('change', function () { draft.model = modelSelect.value; });
    basic.appendChild(field('模型', '', modelSelect));

    var permGroup = el('div', 'bot-config__segment');
    permGroup.setAttribute('role', 'group');
    permGroup.setAttribute('aria-label', '权限');
    PERMISSIONS.forEach(function (permission) {
      var btn = el('button', 'bot-config__segment-btn', permission);
      btn.type = 'button';
      btn.setAttribute('aria-pressed', 'false');
      btn.addEventListener('click', function () {
        draft.permission = permission;
        syncPermissionButtons();
      });
      permissionButtons[permission] = btn;
      permGroup.appendChild(btn);
    });
    basic.appendChild(field('权限', '', permGroup));

    function syncPermissionButtons() {
      PERMISSIONS.forEach(function (permission) {
        permissionButtons[permission].setAttribute('aria-pressed', draft.permission === permission ? 'true' : 'false');
      });
    }

    pauseToggle = switchRow('暂停这个 Bot', '暂停后不再响应会话，也不会触发定时任务');
    pauseToggle.input.checked = !draft.enabled;
    pauseToggle.input.setAttribute('aria-label', '暂停这个 Bot');
    pauseToggle.input.addEventListener('change', function () {
      draft.enabled = !pauseToggle.input.checked;
    });
    basic.appendChild(pauseToggle.row);

    /* Memory panel */
    var memory = panels.memory;
    memory.appendChild(el('p', 'bot-config__section-title', '按项目分开记忆'));
    memory.appendChild(el('p', 'bot-config__notice', '这里的修改会在点击保存后生效，取消不会改动原内容。'));
    memory.appendChild(el('hr', 'bot-config__divider'));

    var captureToggle = switchRow('自动记录要点', '开启后会在会话中捕捉值得保留的信息');
    captureToggle.input.checked = draft.memory;
    captureToggle.input.setAttribute('aria-label', '自动记录要点');
    captureToggle.input.addEventListener('change', function () { draft.memory = captureToggle.input.checked; });
    memory.appendChild(captureToggle.row);

    var memSeg = el('div', 'bot-config__segment');
    memSeg.style.marginTop = '14px';
    memSeg.setAttribute('role', 'tablist');
    memSeg.setAttribute('aria-label', '记忆所属项目');
    var memButtons = {};
    var memTabButtons = [];
    PROJECTS.forEach(function (project, index) {
      var btn = el('button', 'bot-config__segment-btn bot-config__segment-btn--dot', project);
      btn.type = 'button';
      btn.setAttribute('role', 'tab');
      btn.setAttribute('aria-selected', 'false');
      btn.tabIndex = index === 0 ? 0 : -1;
      btn.addEventListener('click', function () { selectMemoryProject(project); });
      memButtons[project] = btn;
      memTabButtons.push(btn);
      memSeg.appendChild(btn);
    });
    memSeg.addEventListener('keydown', function (event) {
      var index = memTabButtons.indexOf(document.activeElement);
      if (index < 0) return;
      var next = -1;
      if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (index + 1) % memTabButtons.length;
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') next = (index - 1 + memTabButtons.length) % memTabButtons.length;
      else if (event.key === 'Home') next = 0;
      else if (event.key === 'End') next = memTabButtons.length - 1;
      if (next < 0) return;
      event.preventDefault();
      memTabButtons[next].focus();
      selectMemoryProject(PROJECTS[next]);
    });
    memory.appendChild(memSeg);

    var noteInput = el('textarea', 'bot-config__textarea');
    noteInput.maxLength = 8000;
    noteInput.placeholder = '记录这个项目里需要长期记住的偏好、约定或背景……';
    noteInput.setAttribute('aria-label', '项目记忆内容');
    noteInput.value = draft.notes[memoryProject] || '';
    noteInput.addEventListener('input', function () {
      draft.notes[memoryProject] = noteInput.value;
      syncMemoryIndicators();
    });
    var noteHead = el('div', 'bot-config__label-row');
    noteHead.style.marginTop = '14px';
    var noteLabel = el('span', 'bot-config__label', '记忆内容');
    var clearNoteBtn = el('button', 'bot-config__link', '清空当前项目');
    clearNoteBtn.type = 'button';
    clearNoteBtn.addEventListener('click', function () {
      delete draft.notes[memoryProject];
      noteInput.value = '';
      syncMemoryIndicators();
    });
    noteHead.appendChild(noteLabel);
    noteHead.appendChild(clearNoteBtn);
    memory.appendChild(noteHead);
    memory.appendChild(noteInput);

    function syncMemoryIndicators() {
      PROJECTS.forEach(function (project, index) {
        var hasContent = typeof draft.notes[project] === 'string' && draft.notes[project].length > 0;
        memButtons[project].classList.toggle('bot-config__segment-btn--dot', hasContent);
        var active = project === memoryProject;
        memButtons[project].setAttribute('aria-selected', active ? 'true' : 'false');
        memTabButtons[index].tabIndex = active ? 0 : -1;
      });
      clearNoteBtn.disabled = !(typeof draft.notes[memoryProject] === 'string' && draft.notes[memoryProject].length > 0);
    }

    function selectMemoryProject(project) {
      draft.notes[memoryProject] = noteInput.value;
      memoryProject = project;
      noteInput.value = draft.notes[memoryProject] || '';
      syncMemoryIndicators();
    }

    /* Routine panel */
    var routine = panels.routine;
    var routineToggle = switchRow('开启定时任务', '仅在本机按设定时间模拟运行，不会发起真实调用');
    routineToggle.input.checked = draft.routine.enabled;
    routineToggle.input.setAttribute('aria-label', '开启定时任务');
    routineToggle.input.addEventListener('change', function () {
      draft.routine.enabled = routineToggle.input.checked;
      syncRunButton();
    });
    routine.appendChild(routineToggle.row);

    var timeInput = el('input', 'bot-config__input');
    timeInput.type = 'time';
    timeInput.value = draft.routine.time;
    timeInput.setAttribute('aria-label', '运行时间');
    timeInput.addEventListener('input', function () {
      draft.routine.time = timeInput.value;
      clearError();
      syncRunButton();
    });
    var routineProject = el('select', 'bot-config__select');
    PROJECTS.forEach(function (project) {
      var option = el('option', '', project);
      option.value = project;
      routineProject.appendChild(option);
    });
    routineProject.value = draft.routine.project;
    routineProject.setAttribute('aria-label', '所属项目');
    routineProject.addEventListener('change', function () {
      draft.routine.project = routineProject.value;
      syncRunButton();
    });
    var grid = el('div', 'bot-config__grid');
    var timeWrap = field('运行时间', '', timeInput);
    var projectWrap = field('所属项目', '', routineProject);
    grid.appendChild(timeWrap);
    grid.appendChild(projectWrap);
    grid.style.marginTop = '14px';
    routine.appendChild(grid);

    var promptInput = el('textarea', 'bot-config__textarea bot-config__textarea--short');
    promptInput.maxLength = 300;
    promptInput.placeholder = '例如：汇总今天的待办与阻塞项';
    promptInput.value = draft.routine.prompt;
    promptInput.setAttribute('aria-label', '定时提示词');
    promptInput.addEventListener('input', function () {
      draft.routine.prompt = promptInput.value;
      clearError();
      syncRunButton();
    });
    routine.appendChild(field('定时提示词', '', promptInput));

    var runRow = el('div', 'bot-config__label-row');
    var runBtn = el('button', 'bot-config__btn bot-config__btn--secondary', '模拟运行一次');
    runBtn.type = 'button';
    var clearHistoryBtn = el('button', 'bot-config__link', '清空记录');
    clearHistoryBtn.type = 'button';
    runRow.appendChild(runBtn);
    runRow.appendChild(clearHistoryBtn);
    routine.appendChild(runRow);
    routine.appendChild(el('p', 'bot-config__notice', '模拟运行只写入下方记录，用来预览定时效果。'));

    var historyList = el('ul', 'bot-config__history');
    historyList.setAttribute('aria-label', '模拟运行记录');
    routine.appendChild(el('hr', 'bot-config__divider'));
    routine.appendChild(el('p', 'bot-config__section-title', '运行记录（最新在前）'));
    routine.appendChild(historyList);

    function renderHistory() {
      historyList.textContent = '';
      if (draft.history.length === 0) {
        var empty = el('li', 'bot-config__empty', '还没有模拟运行记录');
        historyList.appendChild(empty);
        clearHistoryBtn.hidden = true;
        return;
      }
      draft.history.forEach(function (entry) {
        historyList.appendChild(el('li', '', entry));
      });
      clearHistoryBtn.hidden = false;
    }

    function syncRunButton() {
      var ready = draft.routine.enabled && draft.routine.prompt.trim().length > 0;
      runBtn.disabled = !ready;
    }

    runBtn.addEventListener('click', function () {
      var prompt = draft.routine.prompt.trim();
      if (!draft.routine.enabled || !prompt) return;
      var time = /^([01]\d|2[0-3]):[0-5]\d$/.test(draft.routine.time) ? draft.routine.time : '09:00';
      draft.history.unshift('模拟运行 · ' + time + ' · ' + draft.routine.project + ' · ' + prompt);
      if (draft.history.length > MAX_HISTORY) draft.history.length = MAX_HISTORY;
      renderHistory();
    });

    clearHistoryBtn.addEventListener('click', function () {
      draft.history = [];
      renderHistory();
    });

    /* Footer */
    var footer = el('footer', 'bot-config__footer');
    var error = el('span', 'bot-config__error');
    error.setAttribute('role', 'alert');
    error.setAttribute('aria-live', 'polite');
    var actions = el('div', 'bot-config__actions');
    var cancelBtn = el('button', 'bot-config__btn bot-config__btn--secondary', '取消');
    cancelBtn.type = 'button';
    var saveBtn = el('button', 'bot-config__btn bot-config__btn--primary', isNew ? '创建 Bot' : '保存修改');
    saveBtn.type = 'submit';
    actions.appendChild(cancelBtn);
    actions.appendChild(saveBtn);
    footer.appendChild(error);
    footer.appendChild(actions);
    form.appendChild(footer);
    dialog.appendChild(form);
    document.body.appendChild(dialog);

    function clearError() {
      error.textContent = '';
    }

    function setError(message) {
      error.textContent = message;
    }

    function switchTab(id) {
      tabButtons.forEach(function (btn) {
        var active = btn.dataset.tab === id;
        btn.setAttribute('aria-selected', active ? 'true' : 'false');
        btn.tabIndex = active ? 0 : -1;
      });
      Object.keys(panels).forEach(function (key) {
        panels[key].hidden = key !== id;
      });
    }

    tabButtons.forEach(function (btn) {
      btn.addEventListener('click', function () { switchTab(btn.dataset.tab); });
    });

    tablist.addEventListener('keydown', function (event) {
      var index = tabButtons.indexOf(document.activeElement);
      if (index < 0) return;
      var next = -1;
      if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (index + 1) % tabButtons.length;
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') next = (index - 1 + tabButtons.length) % tabButtons.length;
      else if (event.key === 'Home') next = 0;
      else if (event.key === 'End') next = tabButtons.length - 1;
      if (next < 0) return;
      event.preventDefault();
      tabButtons[next].focus();
      switchTab(tabButtons[next].dataset.tab);
    });

    cancelBtn.addEventListener('click', function () { dialog.close(); });
    closeBtn.addEventListener('click', function () { dialog.close(); });
    dialog.addEventListener('click', function (event) {
      if (event.target === dialog) dialog.close();
    });

    function validate() {
      var name = nameInput.value.trim();
      if (!name) {
        switchTab('basic');
        setError('请填写 Bot 名称。');
        nameInput.focus();
        return null;
      }
      var bots = Array.isArray(config.bots) ? config.bots : [];
      var duplicate = bots.some(function (item) {
        return item && typeof item === 'object'
          && item.id !== draft.id
          && asString(item.name).trim().toLowerCase() === name.toLowerCase();
      });
      if (duplicate) {
        switchTab('basic');
        setError('同一房间已有同名 Bot，请换一个名称。');
        nameInput.focus();
        return null;
      }
      var role = roleInput.value.trim();
      var routineState = {
        enabled: draft.routine.enabled,
        time: timeInput.value,
        prompt: promptInput.value.trim(),
        project: routineProject.value
      };
      if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(routineState.time)) {
        switchTab('routine');
        setError('请选择有效的运行时间。');
        timeInput.focus();
        return null;
      }
      if (routineState.enabled && !routineState.prompt) {
        switchTab('routine');
        setError('开启定时任务后，请填写定时提示词。');
        promptInput.focus();
        return null;
      }
      var notes = cloneNotes(draft.notes);
      notes[memoryProject] = noteInput.value;
      Object.keys(notes).forEach(function (key) {
        if (!notes[key]) delete notes[key];
      });
      return {
        id: draft.id,
        name: name,
        role: role,
        model: pick(modelSelect.value, MODELS, '跟随会话'),
        permission: draft.permission,
        enabled: draft.enabled,
        memory: draft.memory,
        notes: notes,
        icon: draft.icon,
        routine: routineState,
        history: draft.history.slice()
      };
    }

    form.addEventListener('submit', function (event) {
      event.preventDefault();
      var updated = validate();
      if (!updated) return;
      clearError();
      try {
        if (onSave) onSave(updated);
      } finally {
        dialog.close();
      }
    });

    dialog.addEventListener('close', function () {
      if (activeDialog === dialog) activeDialog = null;
      if (dialog.isConnected) dialog.remove();
    });

    syncIconButtons();
    syncPermissionButtons();
    syncMemoryIndicators();
    renderHistory();
    syncRunButton();
    activeDialog = dialog;
    dialog.showModal();
    if (isNew) nameInput.focus();
    return dialog;
  }

  ensureStyles();
  window.openBotSettings = openBotSettings;
})();
