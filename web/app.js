import { createLocale } from './locale.js';

const root = document.getElementById('zh-notes');
const tree = root.querySelector('.fn-tree');
const pane = root.querySelector('.fn-workspace');
const menu = root.querySelector('.fn-menu');
const dialog = root.querySelector('.fn-dialog');
const dialogTitle = dialog.querySelector('h2');
const fields = dialog.querySelector('.fn-dialog-fields');
const submit = dialog.querySelector('[data-action="confirm-dialog"]');
const cancel = dialog.querySelector('[data-action="cancel-dialog"]');
const announcement = root.querySelector('.fn-announcement');
const saveError = root.querySelector('.fn-save-error');
const desktop = window.__TAURI__;
const invoke = (command, args) => desktop.core.invoke(command, args);
const { t, setLanguage, getLanguage } = createLocale();
let selectedId = null;
let activeEdit = null;
let menuTarget = null;
let dialogAction = null;
const sessionHistory = new Map();
const historyEntries = [];
let historyUnits = 0;
let storageReady = false;
let dataDirectory = '';
let revision = 0;
let savedRevision = 0;
let saveTimer;
let pendingSave;
let closing = false;
let renderedNoteId = null;

const groups = [];
const notes = [];

const esc = (text) => String(text).replace(/[&<>"']/g, (char) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[char]);
const icon = (name, extra = '') => `<i data-lucide="${name}" class="${extra}" aria-hidden="true"></i>`;
const selectedNote = () => notes.find((note) => note.id === selectedId);
const blockForCard = (card) => selectedNote().blocks.find((block) => block.id === card.dataset.id);
const newId = () => crypto.randomUUID();

function translateShell() {
  document.documentElement.lang = getLanguage();
  root.lang = getLanguage();
  root.querySelectorAll('[data-label]').forEach((item) => { item.textContent = t(item.dataset.label); });
  root.querySelectorAll('[data-aria]').forEach((item) => { item.setAttribute('aria-label', t(item.dataset.aria)); });
}

function showError(message, error) {
  saveError.innerHTML = `<span>${esc(message)} ${esc(error)}</span><button type="button" class="fn-button" data-action="retry-save">${t('retry')}</button>`;
  saveError.hidden = false;
}

function queueSave() {
  if (!storageReady) return;
  revision += 1;
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => { void flushSave().catch(() => {}); }, 320);
}

async function saveChanges() {
  while (savedRevision !== revision) {
    const targetRevision = revision;
    const document = {
      version: 1, groups, notes,
      view: { selectedId, language: getLanguage(), contentScroll: pane.scrollTop, treeScroll: tree.scrollTop },
    };
    await invoke('save_document', { document });
    savedRevision = targetRevision;
  }
  saveError.hidden = true;
}

function flushSave() {
  clearTimeout(saveTimer);
  if (!pendingSave) {
    pendingSave = saveChanges().catch((error) => {
      showError(t('saveFailed'), error);
      throw error;
    }).finally(() => { pendingSave = null; });
  }
  return pendingSave;
}

async function initialize() {
  translateShell();
  try {
    const loaded = await invoke('load_document');
    dataDirectory = loaded.directory;
    const data = loaded.document;
    groups.splice(0, groups.length, ...data.groups);
    notes.splice(0, notes.length, ...data.notes);
    selectedId = data.view.selectedId;
    setLanguage(data.view.language);
    recoverSelection();
    storageReady = true;
    translateShell();
    root.querySelectorAll('.fn-create button, [data-action="settings"]').forEach((button) => { button.disabled = false; });
    render();
    pane.scrollTop = data.view.contentScroll || 0;
    tree.scrollTop = data.view.treeScroll || 0;
  } catch (error) {
    root.querySelectorAll('.fn-create button, [data-action="settings"]').forEach((button) => { button.disabled = true; });
    pane.innerHTML = `<p class="fn-empty">${t('loadFailed')} ${esc(error)}</p><button type="button" class="fn-button" data-action="retry-load">${t('retry')}</button>`;
  }
  await invoke('show_main').catch((error) => { console.error(error); });
}

function noteExcerpt(note) {
  const first = note.blocks.find((block) => block.text.trimStart());
  return first?.text.trimStart().slice(0, 220).replace(/\s+/g, ' ').trim() ?? '';
}

function refreshExcerpt(note) {
  const meta = tree.querySelector(`[data-id="${note.id}"] .fn-note-meta`);
  if (!meta) return;
  const excerpt = noteExcerpt(note);
  let element = meta.querySelector('.fn-note-excerpt');
  if (!excerpt) {
    element?.remove();
    return;
  }
  if (!element) {
    element = document.createElement('span');
    element.className = 'fn-note-excerpt';
    meta.append(element);
  }
  if (element.textContent !== excerpt) element.textContent = excerpt;
}

function noteRow(note) {
  const excerpt = noteExcerpt(note);
  const current = note.id === selectedId ? ' aria-current="page"' : '';
  return `<li><button type="button" class="fn-note" data-action="select" data-context="note" data-id="${note.id}"${current}>
    ${icon('file-text')}<span class="fn-note-meta"><span class="fn-name">${esc(note.name)}</span>
    ${excerpt ? `<span class="fn-note-excerpt">${esc(excerpt)}</span>` : ''}</span></button></li>`;
}

function renderTree() {
  const scroll = tree.scrollTop;
  const independent = notes.filter((note) => !note.groupId);
  tree.innerHTML = `<h2 class="fn-tree-heading">${t('groups')}</h2><ul>${groups.map((group) => `
    <li><button type="button" class="fn-group" data-action="toggle-group" data-context="group" data-id="${group.id}" aria-expanded="${group.open}">
      ${icon('chevron-right', 'fn-caret')}${icon('folder')}<span class="fn-name">${esc(group.name)}</span>
    </button>${group.open ? `<ul class="fn-children">${notes.filter((note) => note.groupId === group.id).map(noteRow).join('')}</ul>` : ''}</li>`).join('')}</ul>
    ${independent.length ? `<div class="fn-independent"><h2 class="fn-tree-heading">${t('independent')}</h2><ul>${independent.map(noteRow).join('')}</ul></div>` : ''}`;
  tree.scrollTop = scroll;
}

function blockCard(block) {
  const editing = block.id === activeEdit?.blockId;
  const editControl = editing
    ? `<button type="button" class="fn-button fn-subtle" data-action="finish">${t('finish')}</button>`
    : `<button type="button" class="fn-button fn-subtle" data-action="collapse" aria-expanded="${!block.collapsed}">${t(block.collapsed ? 'expand' : 'collapse')}</button>
       <button type="button" class="fn-button fn-subtle" data-action="edit">${t('edit')}</button>`;
  return `<article class="fn-block" data-context="block" data-id="${block.id}">
    <header class="fn-block-bar"><div class="fn-block-left">
      ${block.title ? `<h2 class="fn-block-title">${esc(block.title)}</h2>` : ''}
      <div class="fn-block-controls">${editControl}</div>
      ${editing ? `<div class="fn-history">
        <button type="button" class="fn-button fn-subtle" data-action="redo"${activeEdit.redo.length ? '' : ' disabled'}>${t('redo')}</button>
        <button type="button" class="fn-button fn-subtle" data-action="undo"${activeEdit.undo.length ? '' : ' disabled'}>${t('undo')}</button>
      </div>` : ''}
    </div><button type="button" class="fn-button fn-copy" data-action="copy"${block.text.length ? '' : ' disabled'}>${icon('copy')}<span>${t('copy')}</span></button></header>
    ${editing ? `<div class="fn-edit-fields">
      <input type="text" data-field="title" aria-label="${t('title')}" placeholder="${t('title')}" value="${esc(block.title)}">
      <textarea data-field="text" rows="6" aria-label="${t('body')}" placeholder="${t('input')}"></textarea>
    </div>` : `<pre class="fn-text" data-collapsed="${!!block.collapsed}"><span>${esc(block.text)}</span></pre>`}
  </article>`;
}

function renderPane() {
  const note = selectedNote();
  const scroll = renderedNoteId === note?.id ? pane.scrollTop : 0;
  renderedNoteId = note?.id;
  if (!note) {
    pane.innerHTML = `<p class="fn-empty">${t('noNote')}</p>`;
    return;
  }
  const group = groups.find((item) => item.id === note.groupId);
  pane.innerHTML = `<div class="fn-page-head"><div>
      <span class="fn-path">${esc(group?.name ?? t('independent'))}</span><h1 class="fn-page-name">${esc(note.name)}</h1>
    </div><button type="button" class="fn-button fn-primary" data-action="add-block">${icon('plus')}${t('addBlock')}</button></div>
    ${note.blocks.length ? `<div class="fn-blocks">${note.blocks.map(blockCard).join('')}</div>` : `<p class="fn-empty">${t('noBlock')}</p>`}`;
  if (activeEdit) {
    const textarea = pane.querySelector('textarea[data-field="text"]');
    if (textarea) textarea.value = note.blocks.find((block) => block.id === activeEdit.blockId).text;
  }
  pane.scrollTop = scroll;
}

function render() {
  renderTree();
  renderPane();
}

function focusAction(scope, id, action) {
  scope.querySelector(`[data-id="${id}"] [data-action="${action}"]`)?.focus({ preventScroll: true });
}

function startEditing(block) {
  activeEdit = sessionHistory.get(block.id) ?? { blockId: block.id, undo: [], redo: [], batch: null };
  activeEdit.batch = null;
  block.collapsed = false;
  renderPane();
  pane.querySelector('textarea[data-field="text"]').focus();
}

function addBlock() {
  const block = { id: newId(), title: '', text: '' };
  selectedNote().blocks.push(block);
  startEditing(block);
  queueSave();
}

function updateBlockButtons(card, block) {
  card.querySelector('[data-action="copy"]').disabled = !block.text.length;
  card.querySelector('[data-action="undo"]').disabled = !activeEdit.undo.length;
  card.querySelector('[data-action="redo"]').disabled = !activeEdit.redo.length;
}

function remember(stack, field, value) {
  const entry = { stack, field, value };
  stack.push(entry);
  historyEntries.push(entry);
  historyUnits += value.length;
  // Keep the latest change even when a single edit exceeds the usual history budget.
  while (historyEntries.length > 128 || (historyEntries.length > 1 && historyUnits > 512 * 1024)) {
    const oldest = historyEntries.shift();
    oldest.stack.shift();
    historyUnits -= oldest.value.length;
  }
}

function popHistory(stack) {
  const entry = stack.pop();
  if (entry) {
    historyEntries.splice(historyEntries.indexOf(entry), 1);
    historyUnits -= entry.value.length;
  }
  return entry;
}

function discardBlockHistory(blockId) {
  const history = sessionHistory.get(blockId);
  if (!history) return;
  while (history.undo.length) popHistory(history.undo);
  while (history.redo.length) popHistory(history.redo);
  sessionHistory.delete(blockId);
}

function recordEdit(card, block, field, event) {
  const value = event.target.value;
  if (value === block[field]) return;
  const type = event.isComposing || event.inputType === 'insertFromComposition' ? 'composition' : event.inputType;
  const canGroup = ['insertText', 'deleteContentBackward', 'deleteContentForward', 'composition'].includes(type);
  const now = performance.now();
  const previous = activeEdit.batch;
  while (activeEdit.redo.length) popHistory(activeEdit.redo);
  if (!activeEdit.undo.length || !canGroup || previous?.field !== field || previous.type !== type || (type !== 'composition' && now - previous.time > 750)) {
    remember(activeEdit.undo, field, block[field]);
  }
  sessionHistory.set(block.id, activeEdit);
  activeEdit.batch = canGroup ? { field, type, time: now } : null;
  block[field] = value;
  updateBlockButtons(card, block);
  if (field === 'text') refreshExcerpt(selectedNote());
  queueSave();
}

function changeHistory(card, block, action) {
  if (!activeEdit) return;
  const snapshot = popHistory(activeEdit[action]);
  if (!snapshot) return;
  const reverse = action === 'undo' ? 'redo' : 'undo';
  const { field, value } = snapshot;
  remember(activeEdit[reverse], field, block[field]);
  activeEdit.batch = null;
  block[field] = value;
  card.querySelector(`[data-field="${field}"]`).value = value;
  updateBlockButtons(card, block);
  announcement.textContent = t(action === 'undo' ? 'undone' : 'redone');
  if (field === 'text') refreshExcerpt(selectedNote());
  queueSave();
}

function openDialog(title, markup, confirmLabel, action) {
  dialogTitle.textContent = title;
  fields.innerHTML = markup;
  submit.hidden = !confirmLabel;
  submit.textContent = confirmLabel || t('confirm');
  cancel.textContent = t(confirmLabel ? 'cancel' : 'close');
  dialogAction = action;
  dialog.showModal();
  fields.querySelector('input, select, textarea')?.focus();
}

function nameDialog(title, value, action) {
  openDialog(title, `<label for="fn-name-input">${t('name')}</label><input id="fn-name-input" name="value" required maxlength="100" value="${esc(value)}">`, t('confirm'), action);
  fields.querySelector('input').select();
}

function createNote(groupId) {
  nameDialog(t(groupId ? 'newChild' : 'newNote'), '', (name) => {
    if (!name) return false;
    const note = { id: newId(), groupId, name, blocks: [] };
    notes.push(note);
    if (groupId) groups.find((group) => group.id === groupId).open = true;
    selectedId = note.id;
    activeEdit = null;
    render();
    if (!groupId) addBlock();
    queueSave();
  });
}

function confirmDelete(name, content, action) {
  openDialog(t('deleteType', name), `<p>${esc(content)}</p>`, t('delete'), action);
  cancel.focus();
}

function recoverSelection() {
  if (selectedNote()) return;
  selectedId = notes[0]?.id;
  activeEdit = null;
  const group = groups.find((item) => item.id === selectedNote()?.groupId);
  if (group) group.open = true;
}

function showMenu(target, x, y) {
  const entity = target.dataset.context;
  const blockIndex = selectedNote()?.blocks.findIndex((block) => block.id === target.dataset.id);
  let items;
  if (entity === 'group') {
    items = [['child', 'newChild'], ['rename', 'rename'], ['delete', 'delete']];
  } else if (entity === 'note') {
    const note = notes.find((item) => item.id === target.dataset.id);
    items = note.groupId ? [['rename', 'rename'], ['delete', 'delete']] : [['join', 'join', !groups.length], ['rename', 'rename'], ['delete', 'delete']];
  } else {
    items = [['up', 'up', blockIndex === 0], ['down', 'down', blockIndex === selectedNote().blocks.length - 1], ['delete', 'deleteBlock']];
  }
  menuTarget = target;
  menu.innerHTML = items.map(([choice, label, disabled]) => `<button type="button" data-action="menu" data-choice="${choice}"${choice === 'delete' ? ' class="fn-danger"' : ''}${disabled ? ' disabled' : ''}>${t(label)}</button>`).join('');
  menu.hidden = false;
  const bounds = root.getBoundingClientRect();
  menu.style.left = `${Math.max(6, Math.min(x - bounds.left, root.clientWidth - menu.offsetWidth - 6))}px`;
  menu.style.top = `${Math.max(6, Math.min(y - bounds.top, root.clientHeight - menu.offsetHeight - 6))}px`;
  menu.querySelector('button:not([disabled])').focus({ preventScroll: true });
}

function closeMenu(restoreFocus = false) {
  if (restoreFocus) menuTarget?.focus({ preventScroll: true });
  menu.hidden = true;
  menuTarget = null;
}

function applyMenu(choice) {
  const { context, id } = menuTarget.dataset;
  closeMenu(true);
  if (context === 'block') {
    const blocks = selectedNote().blocks;
    const index = blocks.findIndex((block) => block.id === id);
    if (choice === 'delete') {
      confirmDelete(t('block'), t('confirmDeleteBlock'), () => {
        blocks.splice(index, 1);
        discardBlockHistory(id);
        if (activeEdit?.blockId === id) activeEdit = null;
        render();
        queueSave();
      });
    } else {
      const other = index + (choice === 'up' ? -1 : 1);
      [blocks[index], blocks[other]] = [blocks[other], blocks[index]];
      render();
      focusAction(pane, id, 'copy');
      queueSave();
    }
    return;
  }
  const isGroup = context === 'group';
  const list = isGroup ? groups : notes;
  const item = list.find((entry) => entry.id === id);
  if (choice === 'child') {
    createNote(id);
  } else if (choice === 'rename') {
    nameDialog(t('rename'), item.name, (name) => {
      if (!name) return false;
      item.name = name;
      render();
      queueSave();
    });
  } else if (choice === 'join') {
    const options = groups.map((group) => `<option value="${group.id}">${esc(group.name)}</option>`).join('');
    openDialog(t('join'), `<label for="fn-join-select">${t('group')}</label><select id="fn-join-select" name="value">${options}</select>`, t('joinConfirm'), (groupId) => {
      const group = groups.find((entry) => entry.id === groupId);
      item.groupId = group.id;
      group.open = true;
      if (selectedId !== item.id) activeEdit = null;
      selectedId = item.id;
      render();
      queueSave();
    });
  } else if (choice === 'delete') {
    const contained = isGroup ? notes.filter((note) => note.groupId === id).length : 0;
    const what = t(isGroup ? 'group' : 'note');
    const content = contained ? t('confirmDeleteGroup', item.name, contained) : t('confirmDelete', item.name);
    confirmDelete(what, content, () => {
      list.splice(list.indexOf(item), 1);
      if (isGroup) {
        for (let index = notes.length - 1; index >= 0; index--) {
          if (notes[index].groupId !== id) continue;
          for (const block of notes[index].blocks) discardBlockHistory(block.id);
          notes.splice(index, 1);
        }
      } else {
        for (const block of item.blocks) discardBlockHistory(block.id);
      }
      recoverSelection();
      render();
      queueSave();
    });
  }
}

async function copyBlock(block, button) {
  try {
    await invoke('copy_text', { text: block.text });
  } catch {
    openDialog(t('copyBlock'), `<label for="fn-manual-copy">${t('copyManual')}</label><textarea id="fn-manual-copy" rows="6" readonly></textarea>`, '', null);
    const text = fields.querySelector('textarea');
    text.value = block.text;
    text.select();
    return;
  }
  button.dataset.copied = 'true';
  button.querySelector('span').textContent = t('copied');
  announcement.textContent = t('copiedAll');
  setTimeout(() => {
    button.dataset.copied = 'false';
    button.querySelector('span').textContent = t('copy');
    announcement.textContent = '';
  }, 1300);
}

function confirmDialog() {
  const field = fields.querySelector('[name="value"]');
  const value = field?.value.trim() ?? '';
  if (field && !value) {
    field.value = '';
    field.reportValidity();
    return;
  }
  const action = dialogAction;
  dialog.close();
  action?.(value);
}

root.addEventListener('contextmenu', (event) => {
  const target = event.target.closest('[data-context]');
  if (!target || event.target.closest('textarea, input')) return;
  event.preventDefault();
  showMenu(target, event.clientX, event.clientY);
});

root.addEventListener('keydown', (event) => {
  if (!event.isComposing && event.target.dataset.field && (event.ctrlKey || event.metaKey) && !event.altKey) {
    const key = event.key.toLowerCase();
    if (key === 'z' || key === 'y') {
      event.preventDefault();
      const card = event.target.closest('[data-context="block"]');
      changeHistory(card, blockForCard(card), key === 'y' || event.shiftKey ? 'redo' : 'undo');
      return;
    }
  }
  if (dialog.open && event.key === 'Enter' && !event.isComposing && event.target.matches('input[name="value"]')) {
    event.preventDefault();
    confirmDialog();
    return;
  }
  if (event.key === 'Escape' && !menu.hidden) {
    closeMenu(true);
    return;
  }
  if ((event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) && !event.target.closest('textarea, input')) {
    const target = event.target.closest('[data-context]');
    if (!target) return;
    event.preventDefault();
    const bounds = event.target.getBoundingClientRect();
    showMenu(target, bounds.left + 8, bounds.bottom);
  }
});

document.addEventListener('pointerdown', (event) => {
  if (!menu.hidden && !menu.contains(event.target)) closeMenu();
});

root.addEventListener('beforeinput', (event) => {
  if (!event.target.dataset.field || !['historyUndo', 'historyRedo'].includes(event.inputType)) return;
  event.preventDefault();
  const card = event.target.closest('[data-context="block"]');
  changeHistory(card, blockForCard(card), event.inputType === 'historyUndo' ? 'undo' : 'redo');
});

root.addEventListener('compositionstart', (event) => {
  if (event.target.dataset.field && activeEdit) activeEdit.batch = null;
});

root.addEventListener('input', (event) => {
  const field = event.target.dataset.field;
  if (!field) return;
  const card = event.target.closest('[data-context="block"]');
  recordEdit(card, blockForCard(card), field, event);
});

root.addEventListener('click', (event) => {
  const button = event.target.closest('button[data-action]');
  if (!button || button.disabled) return;
  const action = button.dataset.action;
  if (action === 'toggle-group') {
    const group = groups.find((item) => item.id === button.dataset.id);
    group.open = !group.open;
    renderTree();
    tree.querySelector(`[data-id="${group.id}"]`).focus({ preventScroll: true });
    queueSave();
  } else if (action === 'select') {
    if (selectedId !== button.dataset.id) activeEdit = null;
    selectedId = button.dataset.id;
    render();
    tree.querySelector(`[data-id="${selectedId}"]`).focus({ preventScroll: true });
    queueSave();
  } else if (action === 'new-note') {
    createNote(null);
  } else if (action === 'new-group') {
    nameDialog(t('newGroup'), '', (name) => {
      if (!name) return false;
      groups.push({ id: newId(), name, open: true });
      renderTree();
      queueSave();
    });
  } else if (action === 'menu') {
    applyMenu(button.dataset.choice);
  } else if (action === 'cancel-dialog') {
    dialog.close();
  } else if (action === 'confirm-dialog') {
    confirmDialog();
  } else if (action === 'add-block') {
    addBlock();
  } else if (action === 'settings') {
    openSettings();
  } else if (action === 'open-directory') {
    void invoke('open_data_directory').catch((error) => { showError(t('directoryFailed'), error); });
  } else if (action === 'retry-save') {
    void flushSave().catch(() => {});
  } else if (action === 'retry-load') {
    void initialize();
  } else {
    const card = button.closest('[data-context="block"]');
    if (!card) return;
    const block = blockForCard(card);
    if (action === 'copy') copyBlock(block, button);
    if (action === 'undo' || action === 'redo') changeHistory(card, block, action);
    if (action === 'collapse') {
      block.collapsed = !block.collapsed;
      renderPane();
      focusAction(pane, block.id, 'collapse');
      queueSave();
    }
    if (action === 'edit') startEditing(block);
    if (action === 'finish') {
      activeEdit = null;
      render();
      focusAction(pane, block.id, 'edit');
    }
  }
});

function openSettings() {
  openDialog(t('settings'), `<label for="fn-language">${t('language')}</label>
    <select id="fn-language" name="value">
      <option value="zh-CN"${getLanguage() === 'zh-CN' ? ' selected' : ''}>简体中文</option>
      <option value="zh-TW"${getLanguage() === 'zh-TW' ? ' selected' : ''}>繁體中文</option>
    </select>
    <label for="fn-data-directory">${t('dataDirectory')}</label>
    <input id="fn-data-directory" type="text" value="${esc(dataDirectory)}" readonly>
    <button type="button" class="fn-button fn-open-data" data-action="open-directory">${t('openDataDirectory')}</button>`,
  t('confirm'), (nextLanguage) => {
    setLanguage(nextLanguage);
    translateShell();
    render();
    queueSave();
  });
}

tree.addEventListener('scroll', queueSave, { passive: true });
pane.addEventListener('scroll', queueSave, { passive: true });

async function startApp() {
  if (desktop) {
    await desktop.window.getCurrentWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (closing) return;
      closing = true;
      root.inert = true;
      try {
        if (storageReady && selectedId) revision += 1;
        await flushSave();
        await invoke('exit_after_save');
      } catch {
        root.inert = false;
        closing = false;
      }
    });
  }
  await initialize();
}

void startApp().catch((error) => {
  pane.textContent = `${t('loadFailed')} ${error}`;
  if (desktop) void invoke('show_main').catch(() => {});
});
