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
const notice = root.querySelector('.fn-notice');
const backupStatus = root.querySelector('.fn-backup-status');
const desktop = window.__TAURI__;
const invoke = (command, args) => desktop.core.invoke(command, args);
const { t, setLanguage, getLanguage } = createLocale();
let selectedId = null;
let activeEdit = null;
let menuTarget = null;
let dialogAction = null;
let dialogCancelAction = null;
const sessionHistory = new Map();
const historyEntries = [];
let historyUnits = 0;
let storageReady = false;
let dataDirectory = '';
let revision = 0;
let savedRevision = 0;
let saveTimer;
let pendingSave;
let viewTimer;
let pendingView;
let savedView;
let closeError;
let closing = false;
let recoveryBusy = false;
let activeRecovery;
let settingsDraft;
let renderedNoteId = null;
let noticeTimer;
let fontSize = 14;

const groups = [];
const notes = [];
const trash = [];
const draftBlocks = new Set();

const esc = (text) => String(text).replace(/[&<>"']/g, (char) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[char]);
const icon = (name, extra = '') => `<i data-lucide="${name}" class="${extra}" aria-hidden="true"></i>`;
const selectedNote = () => notes.find((note) => note.id === selectedId);
const blockForCard = (card) => selectedNote().blocks.find((block) => block.id === card.dataset.id);
const newId = () => crypto.randomUUID();
const isEmptyBlock = (block) => !block.title.trim() && !block.text.trim();

function translateShell() {
  document.documentElement.lang = getLanguage();
  root.lang = getLanguage();
  root.querySelectorAll('[data-label]').forEach((item) => { item.textContent = t(item.dataset.label); });
  root.querySelectorAll('[data-aria]').forEach((item) => { item.setAttribute('aria-label', t(item.dataset.aria)); });
}

const storageMessages = new Set([
  'mainMissing', 'mainCorrupt', 'mainPresent', 'mainChanged', 'sourceChanged', 'backupUnavailable',
  'recoveryBackupFailed', 'archiveFailed', 'invalidDocument', 'incompatibleDocument',
  'ioPermission', 'ioFull', 'fileInUse', 'fileMissing', 'fileExists',
]);
const storageMessage = (error) => t(storageMessages.has(error?.code) ? error.code : 'fileError');
const canRebuild = (error) => storageReady && ['mainMissing', 'mainCorrupt'].includes(error?.code);

function showBackupStatus(report) {
  backupStatus.hidden = !report?.backupWarning;
}

function showError(message, error) {
  saveError.innerHTML = `<span>${esc(message)} ${esc(storageMessage(error))}</span><div class="fn-inline-actions">
    <button type="button" class="fn-button" data-action="retry-save">${t('retry')}</button>
    ${canRebuild(error) ? `<button type="button" class="fn-button" data-action="rebuild-current">${t('rebuildCurrent')}</button>` : ''}
  </div>`;
  saveError.hidden = false;
}

function queueSave() {
  if (!storageReady) return;
  revision += 1;
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => { void flushSave().catch(() => {}); }, 320);
}

function viewState() {
  return {
    selectedId, language: getLanguage(), fontSize,
    contentScroll: pane.scrollTop, treeScroll: tree.scrollTop,
    openGroups: Object.fromEntries(groups.map((group) => [group.id, group.open])),
  };
}

function documentSnapshot() {
  const savedNotes = draftBlocks.size ? notes.map((note) => ({
    ...note,
    blocks: note.blocks.filter((block) => !draftBlocks.has(block.id) || !isEmptyBlock(block)),
  })) : notes;
  return { version: 1, groups, notes: savedNotes, trash, view: viewState() };
}

function queueView() {
  if (!storageReady) return;
  clearTimeout(viewTimer);
  viewTimer = setTimeout(() => { void flushView().catch(() => {}); }, 650);
}

function flushView() {
  clearTimeout(viewTimer);
  if (!storageReady) return Promise.resolve();
  if (!pendingView) {
    pendingView = (async () => {
      let view = viewState();
      let serialized = JSON.stringify(view);
      while (savedView !== serialized) {
        await invoke('save_view', { view });
        savedView = serialized;
        view = viewState();
        serialized = JSON.stringify(view);
      }
    })().finally(() => { pendingView = null; });
  }
  return pendingView;
}

async function saveChanges() {
  while (savedRevision !== revision) {
    const targetRevision = revision;
    const report = await invoke('save_document', { document: documentSnapshot() });
    savedRevision = targetRevision;
    showBackupStatus(report);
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
    trash.splice(0, trash.length, ...data.trash);
    const { view } = loaded;
    for (const group of groups) {
      if (Object.hasOwn(view.openGroups, group.id)) group.open = view.openGroups[group.id];
    }
    selectedId = view.selectedId;
    setLanguage(view.language);
    fontSize = Math.min(24, Math.max(12, view.fontSize ?? 14));
    root.style.setProperty('--fn-reading-size', fontSize + 'px');
    recoverSelection();
    storageReady = true;
    translateShell();
    showBackupStatus(loaded);
    root.querySelectorAll('.fn-create button, [data-action="settings"]').forEach((button) => { button.disabled = false; });
    render();
    pane.scrollTop = view.contentScroll || 0;
    tree.scrollTop = view.treeScroll || 0;
  } catch (error) {
    storageReady = false;
    showBackupStatus(null);
    root.querySelectorAll('.fn-create button, [data-action="settings"]').forEach((button) => { button.disabled = true; });
    showLoadError(error);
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
  const history = sessionHistory.get(block.id);
  const editControl = editing
    ? `<button type="button" class="fn-button fn-subtle" data-action="finish">${t('finish')}</button>`
    : `<button type="button" class="fn-button fn-subtle" data-action="collapse" aria-expanded="${!block.collapsed}">${t(block.collapsed ? 'expand' : 'collapse')}</button>
       <button type="button" class="fn-button fn-subtle" data-action="edit">${t('edit')}</button>`;
  return `<article class="fn-block" data-context="block" data-id="${block.id}">
    <header class="fn-block-bar"><div class="fn-block-left">
      ${block.title ? `<h2 class="fn-block-title">${esc(block.title)}</h2>` : ''}
      <div class="fn-block-controls">${editControl}</div>
       ${editing || history?.undo.length || history?.redo.length ? `<div class="fn-history">
        <button type="button" class="fn-button fn-subtle" data-action="redo"${history?.redo.length ? '' : ' disabled'}>${t('redo')}</button>
        <button type="button" class="fn-button fn-subtle" data-action="undo"${history?.undo.length ? '' : ' disabled'}>${t('undo')}</button>
      </div>` : ''}
    </div><button type="button" class="fn-button fn-copy" data-action="copy"${block.text.length ? '' : ' disabled'}>${icon('copy')}<span>${t('copy')}</span></button></header>
    ${editing ? `<div class="fn-edit-fields">
      <input type="text" data-field="title" aria-label="${t('title')}" placeholder="${t('title')}" value="${esc(block.title)}">
       <textarea data-field="text" rows="3" aria-label="${t('body')}" placeholder="${t('input')}"></textarea>
    </div>` : `<pre class="fn-text" data-collapsed="${!!block.collapsed}"><span>${esc(block.text)}</span></pre>`}
  </article>`;
}

function updateBlockLayout() {
  const editor = pane.querySelector('.fn-edit-fields textarea');
  if (editor && !CSS.supports('field-sizing', 'content')) {
    editor.style.height = 'auto';
    editor.style.height = editor.scrollHeight + editor.offsetHeight - editor.clientHeight + 'px';
  }
  for (const text of pane.querySelectorAll('.fn-text')) {
    const style = getComputedStyle(text);
    const contentHeight = text.scrollHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
    text.closest('.fn-block').querySelector('[data-action="collapse"]').hidden =
      contentHeight <= 6 * parseFloat(style.lineHeight) + 1;
  }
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
  updateBlockLayout();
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
  if (activeEdit?.blockId !== block.id) finishEditing();
  activeEdit = sessionHistory.get(block.id) ?? { blockId: block.id, undo: [], redo: [], batch: null };
  activeEdit.batch = null;
  renderPane();
  pane.querySelector('textarea[data-field="text"]').focus();
}

function finishEditing() {
  if (!activeEdit) return;
  const { blockId } = activeEdit;
  activeEdit = null;
  if (!draftBlocks.delete(blockId)) return;
  const blocks = selectedNote()?.blocks;
  const index = blocks?.findIndex((block) => block.id === blockId) ?? -1;
  if (index >= 0 && isEmptyBlock(blocks[index])) {
    blocks.splice(index, 1);
    discardBlockHistory(blockId);
  }
}

function addBlock() {
  const block = { id: newId(), title: '', text: '' };
  draftBlocks.add(block.id);
  selectedNote().blocks.push(block);
  startEditing(block);
}

function updateBlockButtons(card, block, history) {
  card.querySelector('[data-action="copy"]').disabled = !block.text.length;
  card.querySelector('[data-action="undo"]').disabled = !history.undo.length;
  card.querySelector('[data-action="redo"]').disabled = !history.redo.length;
}

function remember(stack, field, value) {
  const entry = { stack, field, value };
  stack.push(entry);
  historyEntries.push(entry);
  historyUnits += value.length;
  // Preserve the most recent undo and redo for each block until the application exits.
  while (historyEntries.length > 128 || historyUnits > 512 * 1024) {
    const index = historyEntries.findIndex((item) => item.stack.length > 1 && item.stack[0] === item);
    if (index < 0) break;
    const [oldest] = historyEntries.splice(index, 1);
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
  updateBlockButtons(card, block, activeEdit);
  if (field === 'text') {
    refreshExcerpt(selectedNote());
    if (!CSS.supports('field-sizing', 'content')) updateBlockLayout();
  }
  queueSave();
}

function changeHistory(card, block, action) {
  const history = sessionHistory.get(block.id);
  if (!history) return;
  const snapshot = popHistory(history[action]);
  if (!snapshot) return;
  const reverse = action === 'undo' ? 'redo' : 'undo';
  const { field, value } = snapshot;
  remember(history[reverse], field, block[field]);
  history.batch = null;
  block[field] = value;
  const editor = card.querySelector(`[data-field="${field}"]`);
  if (editor) {
    editor.value = value;
    updateBlockButtons(card, block, history);
    updateBlockLayout();
  } else {
    renderPane();
    const nextAction = history[action].length ? action : reverse;
    focusAction(pane, block.id, nextAction);
  }
  announcement.textContent = t(action === 'undo' ? 'undone' : 'redone');
  if (field === 'text') refreshExcerpt(selectedNote());
  queueSave();
}

function openDialog(title, markup, confirmLabel, action, onCancel = null) {
  dialogTitle.textContent = title;
  fields.innerHTML = markup;
  submit.hidden = !confirmLabel;
  submit.textContent = confirmLabel || t('confirm');
  cancel.textContent = t(confirmLabel ? 'cancel' : 'close');
  dialogAction = action;
  dialogCancelAction = onCancel;
  if (!dialog.open) dialog.showModal();
  const firstField = fields.querySelector('input, select, textarea, button:not([disabled])');
  (firstField ?? cancel).focus();
}

function cancelDialog() {
  dialog.close();
  dialogCancelAction?.();
}

function nameDialog(title, value, action) {
  openDialog(title, `<label for="fn-name-input">${t('name')}</label><input id="fn-name-input" name="value" required maxlength="100" value="${esc(value)}">`, t('confirm'), action);
  fields.querySelector('input').select();
}

function createNote(groupId) {
  nameDialog(t(groupId ? 'newChild' : 'newNote'), '', (name) => {
    if (!name) return false;
    finishEditing();
    const note = { id: newId(), groupId, name, blocks: [] };
    notes.push(note);
    if (groupId) groups.find((group) => group.id === groupId).open = true;
    selectedId = note.id;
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
  selectedId = notes[0]?.id ?? null;
  activeEdit = null;
  const group = groups.find((item) => item.id === selectedNote()?.groupId);
  if (group) group.open = true;
}

function showNotice(message, trashId) {
  clearTimeout(noticeTimer);
  notice.innerHTML = `<span>${esc(message)}</span>${trashId
    ? `<button type="button" class="fn-button" data-action="restore-trash" data-id="${trashId}">${t('undoDelete')}</button>` : ''}`;
  notice.hidden = false;
  noticeTimer = setTimeout(() => { notice.hidden = true; }, trashId ? 10000 : 2500);
}

function putInTrash(item) {
  const entry = { id: newId(), deletedAt: Date.now(), ...item };
  trash.unshift(entry);
  showNotice(t('movedToTrash'), entry.id);
}

function restoreTrash(id) {
  const index = trash.findIndex((entry) => entry.id === id);
  if (index < 0) return;
  const [entry] = trash.splice(index, 1);
  if (entry.kind === 'group') {
    groups.splice(entry.index, 0, entry.group);
    for (const { index, note } of entry.notes) notes.splice(index, 0, note);
  } else if (entry.kind === 'note') {
    if (!groups.some((group) => group.id === entry.note.groupId)) entry.note.groupId = null;
    notes.splice(entry.index, 0, entry.note);
  } else {
    let note = notes.find((note) => note.id === entry.noteId);
    if (!note) {
      note = { id: newId(), name: entry.noteName, groupId: null, blocks: [] };
      notes.push(note);
    }
    note.blocks.splice(entry.index, 0, entry.block);
  }
  recoverSelection();
  render();
  queueSave();
  queueView();
  showNotice(t('restored'));
  if (dialog.open) openTrash();
}

function trashTitle(entry) {
  if (entry.kind === 'group') return entry.group.name;
  if (entry.kind === 'note') return entry.note.name;
  return t('trashBlockName', entry.noteName, entry.block.title || entry.block.text.trim().slice(0, 30) || t('block'));
}

function trashDate(timestamp) {
  return new Date(timestamp).toLocaleString(getLanguage());
}

function openTrash() {
  captureSettings();
  const items = trash.map((entry) => `<li>
    <div><strong>${esc(trashTitle(entry))}</strong>
    <span>${t(entry.kind)} · ${esc(trashDate(entry.deletedAt))}</span></div>
    <button type="button" class="fn-button" data-action="restore-trash" data-id="${entry.id}">${t('restore')}</button>
    <button type="button" class="fn-button fn-danger" data-action="purge-trash" data-id="${entry.id}">${t('purge')}</button>
  </li>`).join('');
  const bytes = items ? new Blob([JSON.stringify(trash)]).size : 0;
  const size = new Intl.NumberFormat(getLanguage(), { style: 'unit', unit: bytes >= 1024 * 1024 ? 'megabyte' : 'kilobyte',
    maximumFractionDigits: 1 }).format(bytes / (bytes >= 1024 * 1024 ? 1024 * 1024 : 1024));
  openDialog(t('trash'), `${items ? `<p>${t('trashSize', trash.length, size)}</p><ul class="fn-trash-list">${items}</ul>` : `<p>${t('trashEmpty')}</p>`}
    <div class="fn-inline-actions">
      <button type="button" class="fn-button" data-action="settings">${t('backToSettings')}</button>
      ${items ? `<button type="button" class="fn-button fn-danger" data-action="empty-trash">${t('emptyTrash')}</button>` : ''}
    </div>`, '', null, () => { settingsDraft = null; });
}

function removeTrash(id) {
  const entry = trash.find((item) => item.id === id);
  if (id && !entry) return;
  const title = entry ? t('purge') : t('emptyTrash');
  openDialog(title, `<p>${esc(entry ? t('purgeConfirm', trashTitle(entry)) : t('emptyTrashConfirm'))}</p>
    <p>${t('purgeBackupHint')}</p>`, title, () => {
    const removed = entry ? trash.splice(trash.indexOf(entry), 1) : trash.splice(0);
    for (const item of removed) {
      if (item.kind === 'block') discardBlockHistory(item.block.id);
      const removedNotes = item.kind === 'group' ? item.notes.map(({ note }) => note)
        : item.kind === 'note' ? [item.note] : [];
      for (const note of removedNotes) {
        for (const block of note.blocks) discardBlockHistory(block.id);
      }
    }
    notice.hidden = true;
    queueSave();
    openTrash();
  }, openTrash);
  cancel.focus();
}

function showMenu(target, x, y) {
  const entity = target.dataset.context;
  const blockIndex = selectedNote()?.blocks.findIndex((block) => block.id === target.dataset.id);
  let items;
  if (entity === 'group') {
    items = [['child', 'newChild'], ['rename', 'rename'], ['delete', 'delete']];
  } else if (entity === 'note') {
    const note = notes.find((item) => item.id === target.dataset.id);
    items = [
      ['join', 'moveTo', !note.groupId && !groups.length],
      ['copy-note', 'copyNote', !note.blocks.some((block) => !isEmptyBlock(block))],
      ['rename', 'rename'], ['delete', 'delete'],
    ];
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
    const note = selectedNote();
    const blocks = note.blocks;
    const index = blocks.findIndex((block) => block.id === id);
    if (choice === 'delete') {
      confirmDelete(t('block'), t('confirmDeleteBlock'), () => {
        const [block] = blocks.splice(index, 1);
        const emptyDraft = draftBlocks.delete(id) && isEmptyBlock(block);
        if (emptyDraft) discardBlockHistory(id);
        else putInTrash({ kind: 'block', index, noteId: note.id, noteName: note.name, block });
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
  } else if (choice === 'copy-note') {
    const text = item.blocks.filter((block) => !isEmptyBlock(block))
      .map((block) => [block.title, block.text].filter(Boolean).join('\n')).join('\n\n');
    void copyText(text, t('copyNote')).then((copied) => { if (copied) showNotice(t('copiedNote')); });
  } else if (choice === 'rename') {
    nameDialog(t('rename'), item.name, (name) => {
      if (!name) return false;
      item.name = name;
      render();
      queueSave();
    });
  } else if (choice === 'join') {
    const options = groups.filter((group) => group.id !== item.groupId)
      .map((group) => `<option value="${group.id}">${esc(group.name)}</option>`);
    if (item.groupId) options.unshift(`<option value=":independent">${t('independent')}</option>`);
    openDialog(t('moveTo'), `<label for="fn-join-select">${t('destination')}</label><select id="fn-join-select" name="value">${options.join('')}</select>`, t('move'), (groupId) => {
      const group = groups.find((entry) => entry.id === groupId);
      item.groupId = group?.id ?? null;
      if (group) group.open = true;
      if (selectedId !== item.id) finishEditing();
      selectedId = item.id;
      render();
      queueSave();
      queueView();
    });
  } else if (choice === 'delete') {
    const contained = isGroup ? notes.filter((note) => note.groupId === id).length : 0;
    const what = t(isGroup ? 'group' : 'note');
    const content = contained ? t('confirmDeleteGroup', item.name, contained) : t('confirmDelete', item.name);
    confirmDelete(what, content, () => {
      if (isGroup ? selectedNote()?.groupId === id : selectedId === id) finishEditing();
      const index = list.indexOf(item);
      list.splice(index, 1);
      if (isGroup) {
        const contained = notes.map((note, index) => ({ note, index })).filter(({ note }) => note.groupId === id);
        for (const child of [...contained].reverse()) notes.splice(child.index, 1);
        putInTrash({ kind: 'group', index, group: item, notes: contained });
      } else {
        putInTrash({ kind: 'note', index, note: item });
      }
      recoverSelection();
      render();
      queueSave();
      queueView();
    });
  }
}

async function copyText(text, title) {
  try {
    await invoke('copy_text', { text });
    return true;
  } catch {
    openDialog(title, `<label for="fn-manual-copy">${t('copyManual')}</label><textarea id="fn-manual-copy" rows="6" readonly></textarea>`, '', null);
    const selection = fields.querySelector('textarea');
    selection.value = text;
    selection.select();
    return false;
  }
}

async function copyBlock(block, button) {
  if (!await copyText(block.text, t('copyBlock'))) return;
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

dialog.addEventListener('cancel', (event) => {
  event.preventDefault();
  cancelDialog();
});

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
    queueView();
  } else if (action === 'select') {
    if (selectedId !== button.dataset.id) finishEditing();
    selectedId = button.dataset.id;
    render();
    tree.querySelector(`[data-id="${selectedId}"]`).focus({ preventScroll: true });
    queueView();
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
    cancelDialog();
  } else if (action === 'confirm-dialog') {
    confirmDialog();
  } else if (action === 'add-block') {
    addBlock();
  } else if (action === 'settings') {
    openSettings();
  } else if (action === 'open-trash') {
    openTrash();
  } else if (action === 'restore-trash') {
    restoreTrash(button.dataset.id);
  } else if (action === 'purge-trash' || action === 'empty-trash') {
    removeTrash(button.dataset.id);
  } else if (action === 'open-backups') {
    void openBackups();
  } else if (action === 'import-copy') {
    void previewRecovery();
  } else if (action === 'restore-entire') {
    confirmRecovery(null);
  } else if (action === 'show-recovery-preview') {
    if (activeRecovery) showRecoveryPreview(activeRecovery);
  } else if (action === 'rebuild-current' || action === 'rebuild-and-close') {
    confirmRebuild(action === 'rebuild-and-close');
  } else if (action === 'open-directory') {
    void invoke('open_data_directory').catch(() => { showNotice(t('directoryFailed')); });
  } else if (action === 'retry-save') {
    void flushSave().catch(() => {});
  } else if (action === 'retry-load') {
    void initialize();
  } else if (action === 'retry-close') {
    void attemptClose();
  } else if (action === 'copy-and-close') {
    void attemptClose('copy');
  } else if (action === 'discard-and-close') {
    openDialog(t('discardAndClose'), `<p>${t('discardCloseConfirm')}</p>`, t('discardAndClose'), () => {
      void attemptClose('discard');
    }, () => showCloseDialog(closeError));
    cancel.focus();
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
      finishEditing();
      render();
      if (selectedNote()?.blocks.includes(block)) focusAction(pane, block.id, 'edit');
      else pane.querySelector('[data-action="add-block"]')?.focus({ preventScroll: true });
    }
  }
});

function captureSettings() {
  const language = fields.querySelector('#fn-language');
  const size = fields.querySelector('#fn-font-size');
  if (language && size) settingsDraft = { language: language.value, fontSize: Number(size.value) };
}

function openSettings() {
  const draft = settingsDraft ?? { language: getLanguage(), fontSize };
  openDialog(t('settings'), `<label for="fn-language">${t('language')}</label>
    <select id="fn-language" name="value">
      <option value="zh-CN"${draft.language === 'zh-CN' ? ' selected' : ''}>简体中文</option>
      <option value="zh-TW"${draft.language === 'zh-TW' ? ' selected' : ''}>繁體中文</option>
    </select>
    <label for="fn-font-size">${t('fontSize')}</label>
    <select id="fn-font-size">
      ${Array.from({ length: 13 }, (_, index) => index + 12).map((size) =>
        `<option value="${size}"${size === draft.fontSize ? ' selected' : ''}>${size}</option>`).join('')}
    </select>
    <label for="fn-data-directory">${t('dataDirectory')}</label>
    <input id="fn-data-directory" type="text" value="${esc(dataDirectory)}" readonly>
    <div class="fn-inline-actions">
      <button type="button" class="fn-button" data-action="open-directory">${t('openDataDirectory')}</button>
      <button type="button" class="fn-button" data-action="open-trash">${t('trash')}</button>
      <button type="button" class="fn-button" data-action="open-backups">${t('backupAndRecovery')}</button>
    </div>`, t('confirm'), (nextLanguage) => {
    setLanguage(nextLanguage);
    fontSize = Number(fields.querySelector('#fn-font-size').value);
    settingsDraft = null;
    root.style.setProperty('--fn-reading-size', fontSize + 'px');
    translateShell();
    render();
    queueView();
  }, () => { settingsDraft = null; });
}

function showLoadError(error) {
  pane.innerHTML = `<p class="fn-empty">${t('loadFailed')} ${esc(storageMessage(error))}</p>
    <div class="fn-inline-actions">
      <button type="button" class="fn-button" data-action="retry-load">${t('retry')}</button>
      <button type="button" class="fn-button" data-action="open-backups">${t('restoreBackup')}</button>
      <button type="button" class="fn-button" data-action="import-copy">${t('importCopy')}</button>
      <button type="button" class="fn-button" data-action="open-directory">${t('openDataDirectory')}</button>
    </div>`;
}

function recoveryError(error) {
  openDialog(t('restoreFailed'), `<p role="alert">${esc(storageMessage(error))}</p>`, '', null, () => {
    if (activeRecovery) void openBackups();
    else if (storageReady && settingsDraft) openSettings();
  });
}

async function runRecovery(task, onError = recoveryError) {
  if (closing || recoveryBusy) return;
  recoveryBusy = true;
  root.inert = true;
  dialog.inert = true;
  try {
    await task();
  } catch (error) {
    onError(error);
  } finally {
    dialog.inert = false;
    root.inert = false;
    recoveryBusy = false;
    if (dialog.open) (fields.querySelector('select, button:not([disabled])') ?? cancel).focus();
  }
}

function openBackups() {
  captureSettings();
  return runRecovery(async () => {
    await endRecovery();
    const backups = await invoke('list_backups').catch(() => null);
    const options = (backups ?? []).map((id) => `<option value="${id}">${esc(trashDate(id))}</option>`).join('');
    openDialog(t('backupAndRecovery'), `${options
      ? `<label for="fn-backup">${t('backupDate')}</label><select id="fn-backup" name="value">${options}</select>`
      : `<p>${t(backups ? 'noBackups' : 'backupUnavailable')}</p>`}
      <div class="fn-inline-actions">
        ${storageReady ? `<button type="button" class="fn-button" data-action="settings">${t('backToSettings')}</button>` : ''}
        <button type="button" class="fn-button" data-action="import-copy">${t('importCopy')}</button>
      </div>`, options ? t('previewRecovery') : '', (timestamp) => { void previewRecovery(Number(timestamp)); },
    () => { settingsDraft = null; });
  });
}

async function endRecovery() {
  if (!activeRecovery) return;
  await invoke('cancel_recovery', { token: activeRecovery.token });
  activeRecovery = null;
}

function previewRecovery(timestamp) {
  return runRecovery(async () => {
    const preview = timestamp === undefined
      ? await invoke('preview_import', { title: t('importCopy') })
      : await invoke('preview_backup', { timestamp });
    if (preview) showRecoveryPreview(preview);
  });
}

function showRecoveryPreview(preview, selectedNoteId = null, restored = false) {
  activeRecovery = preview;
  const noteOptions = preview.notes.map((note) =>
    `<option value="${note.id}"${note.id === selectedNoteId ? ' selected' : ''}>${esc(note.name)}</option>`).join('');
  const oneNote = storageReady && noteOptions;
  const name = preview.timestamp ? trashDate(preview.timestamp) : preview.name;
  const restoredNote = restored && preview.notes.find((note) => note.id === selectedNoteId);
  openDialog(t('previewRecovery'), `<p>${esc(name)}</p>
    <p>${t('recoveryCounts', preview.notes.length, preview.groupCount, preview.trashCount)}</p>
    ${restoredNote ? `<p role="status">${esc(t('recoveryNoteRestored', restoredNote.name))}</p>` : ''}
    ${oneNote ? `<label for="fn-recovery-note">${t('recoveryNote')}</label>
      <select id="fn-recovery-note" name="value">${noteOptions}</select><p class="fn-recovery-excerpt"></p>` : ''}
    <div class="fn-inline-actions"><button type="button" class="fn-button" data-action="restore-entire">${t('restoreEntire')}</button></div>`,
  oneNote ? t('restoreOne') : '', (id) => confirmRecovery(id), () => { void openBackups(); });
  cancel.textContent = t('backToBackups');
  const selector = fields.querySelector('#fn-recovery-note');
  if (selector) {
    const updateExcerpt = () => {
      const selected = preview.notes.find((note) => note.id === selector.value);
      fields.querySelector('.fn-recovery-excerpt').textContent = selected?.excerpt ?? '';
    };
    selector.addEventListener('change', updateExcerpt);
    updateExcerpt();
  }
}

function confirmRecovery(noteId, rebuilt = false) {
  const preview = activeRecovery;
  if (!preview) return;
  const title = t(noteId ? 'restoreOne' : 'restoreEntire');
  const note = preview.notes.find((note) => note.id === noteId);
  const message = note ? t('restoreOneConfirm', note.name)
    : t(storageReady ? 'restoreEntireConfirm' : 'restoreEntireStartupConfirm');
  const backToPreview = () => showRecoveryPreview(preview, noteId);
  openDialog(title, `${rebuilt ? `<p role="status">${t('rebuilt')}</p>` : ''}<p>${esc(message)}</p>`, t('restore'), () => {
    void runRecovery(async () => {
      const oldBlocks = noteId ? notes.find((item) => item.id === noteId)?.blocks ?? [] : [];
      if (storageReady) {
        await flushSave();
        await flushView().catch(() => {});
      }
      const report = await invoke('apply_recovery', {
        token: preview.token, noteId, view: storageReady ? viewState() : null,
      });
      activeEdit = null;
      draftBlocks.clear();
      savedRevision = revision;
      if (!noteId) activeRecovery = null;
      settingsDraft = null;
      if (noteId) {
        for (const block of oldBlocks) discardBlockHistory(block.id);
      } else {
        for (const id of sessionHistory.keys()) discardBlockHistory(id);
      }
      await initialize();
      if (noteId) {
        for (const block of notes.find((item) => item.id === noteId)?.blocks ?? []) discardBlockHistory(block.id);
      }
      if (storageReady) {
        saveError.hidden = true;
        showBackupStatus(report);
        if (noteId) showRecoveryPreview(preview, noteId, true);
        else showNotice(t('restored'));
      } else {
        await endRecovery();
      }
    }, (error) => {
      if (!canRebuild(error)) {
        recoveryError(error);
        return;
      }
      openDialog(t('restoreFailed'), `<p role="alert">${esc(storageMessage(error))}</p>
        <p>${t('rebuildBeforeRecovery')}</p>`, t('rebuildCurrent'),
      () => confirmRebuild(false, () => confirmRecovery(noteId, true), backToPreview), backToPreview);
      cancel.focus();
    });
  }, backToPreview);
  cancel.focus();
}

function confirmRebuild(closeAfter, onSuccess = null, onCancel = null) {
  const title = t('rebuildCurrent');
  openDialog(title, `<p>${t('rebuildConfirm')}</p>`, title, () => {
    if (closeAfter) void attemptClose('rebuild');
    else void runRecovery(async () => {
      await rebuildCurrent();
      onSuccess?.();
    });
  }, closeAfter ? () => showCloseDialog(closeError) : onCancel);
  cancel.focus();
}

async function rebuildCurrent() {
  clearTimeout(saveTimer);
  await pendingSave?.catch(() => {});
  const report = await invoke('rebuild_document', { document: documentSnapshot() });
  savedRevision = revision;
  saveError.hidden = true;
  showBackupStatus(report);
  showNotice(t('rebuilt'));
}

function showCloseDialog(error, copyError) {
  const copyFeedback = copyError?.code === 'fileExists' ? t('fileExists') : copyError
    ? t('copyFileFailed') + ' ' + storageMessage(copyError) : '';
  openDialog(t('closeSaveFailed'), `<p>${t('closeSaveHint')}</p>
    <p>${esc(storageMessage(error))}</p>
    ${copyFeedback ? `<p role="alert">${esc(copyFeedback)}</p>` : ''}
    <div class="fn-inline-actions">
      <button type="button" class="fn-button fn-primary" data-action="retry-close">${t('retry')}</button>
      ${canRebuild(error) ? `<button type="button" class="fn-button" data-action="rebuild-and-close">${t('rebuildAndClose')}</button>` : ''}
      <button type="button" class="fn-button" data-action="copy-and-close">${t('copyAndClose')}</button>
      <button type="button" class="fn-button fn-danger" data-action="discard-and-close">${t('discardAndClose')}</button>
    </div>`, '', null);
  cancel.textContent = t('continueEditing');
  cancel.focus();
}

async function attemptClose(mode = 'save') {
  if (closing || recoveryBusy) return;
  closing = true;
  root.inert = true;
  dialog.inert = true;
  try {
    await endRecovery().catch(() => {});
    if (mode === 'save') await flushSave();
    if (mode === 'rebuild') await rebuildCurrent();
    if (mode === 'copy') {
      const local = new Date();
      const stamp = new Date(local.valueOf() - local.getTimezoneOffset() * 60000)
        .toISOString().slice(0, 19).replace(/[T:]/g, '-');
      const saved = await invoke('save_copy', {
        document: documentSnapshot(), title: t('saveCopy'), suggestedName: 'ZH便签-副本-' + stamp + '.json',
      });
      if (!saved) return;
    }
    clearTimeout(saveTimer);
    await flushView().catch(() => {});
    await invoke('exit_after_save');
  } catch (error) {
    if (mode === 'copy') showCloseDialog(closeError, error);
    else {
      closeError = error;
      showCloseDialog(error);
    }
  } finally {
    dialog.inert = false;
    root.inert = false;
    closing = false;
    if (dialog.open && !dialogAction) cancel.focus();
  }
}

tree.addEventListener('scroll', queueView, { passive: true });
pane.addEventListener('scroll', queueView, { passive: true });
new ResizeObserver(updateBlockLayout).observe(pane);
void document.fonts.ready.then(updateBlockLayout);

async function startApp() {
  if (desktop) {
    await desktop.window.getCurrentWindow().onCloseRequested((event) => {
      event.preventDefault();
      void attemptClose();
    });
  }
  await initialize();
}

void startApp().catch((error) => {
  showLoadError(error);
  if (desktop) void invoke('show_main').catch(() => {});
});
