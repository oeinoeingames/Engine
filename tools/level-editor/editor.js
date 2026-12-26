import { axisName, colorFor, moveInView, Preview, previewData, resolveObject, vector } from './preview.js';

const byId = id => document.getElementById(id);
const ui = Object.fromEntries([
  'project', 'scenes', 'objects', 'count', 'scene-title', 'scene-path', 'view', 'snap', 'fit',
  'preview', 'zoom', 'empty-preview', 'axes', 'properties', 'undo', 'redo', 'save', 'check', 'reimport',
  'status', 'reload', 'diagnostics', 'diagnostics-toggle', 'diagnostic-count',
].map(id => [id, byId(id)]));
const preview = new Preview(ui.preview, ui.zoom);
let project = null;
let current = null;
let scene = null;
let selection = null;
let prefabs = new Map();
let baseline = '';
let undo = [];
let redo = [];
let drag = null;
let busy = false;
let polling = false;
let conflict = false;
let report = null;
const changedAssets = new Set();
const historyLimit = 80;

function element(tag, className, text) {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

async function request(path, data) {
  const response = await fetch(path, data === undefined ? undefined : {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data),
  });
  const result = await response.json();
  if (!response.ok) throw Object.assign(new Error(result.error), { status: response.status });
  return result;
}

function status(text, kind = '') {
  ui.status.textContent = text;
  ui.status.dataset.kind = kind;
}

function dirty() {
  return Boolean(scene) && JSON.stringify(scene) !== baseline;
}

function updateControls() {
  const editing = busy || Boolean(drag);
  ui.undo.disabled = editing || !undo.length;
  ui.redo.disabled = editing || !redo.length;
  ui.save.disabled = editing || !dirty() || conflict;
  ui.check.disabled = editing || !project;
  ui.reimport.disabled = editing || !project;
  ui.reload.hidden = !conflict;
}

function list(type, data = scene) {
  const entries = type === 'object' ? data?.objects : data?.spawns;
  return Array.isArray(entries) ? entries.filter(item => typeof item?.id === 'string') : [];
}

function selectedObject(data = scene) {
  return selection && list(selection.type, data).find(item => item.id === selection.id);
}

function row(text, icon, active, activate, color) {
  const button = element('button', 'list-row');
  button.type = 'button';
  button.title = text;
  button.setAttribute('aria-pressed', active);
  const marker = element('span', 'row-icon', icon);
  marker.setAttribute('aria-hidden', 'true');
  if (color) marker.style.setProperty('--row-color', color);
  button.append(marker, element('span', 'row-label', text));
  button.addEventListener('click', activate);
  return button;
}

function renderScenes() {
  ui.scenes.replaceChildren();
  for (const entry of project?.scenes ?? []) {
    ui.scenes.append(row(String(entry.id ?? entry.file ?? 'Invalid scene'), entry.error ? '!' : '◇',
      current?.id === entry.id, () => openScene(entry)));
  }
  if (!project?.scenes.length) ui.scenes.append(element('p', 'empty', 'No scenes in the index.'));
}

function entityRow(object, type) {
  const kind = type === 'spawn' ? 'spawn' : resolveObject(object, prefabs).kind;
  const selected = selection?.id === object.id && selection.type === type;
  return row(object.id, type === 'spawn' ? '△' : '▪', selected, () => select({ type, id: object.id }), colorFor(kind));
}

function renderTree() {
  ui.objects.replaceChildren();
  ui.count.textContent = '';
  if (!scene) {
    ui.objects.append(element('p', 'empty', current?.error ?? 'Open a scene to view its objects.'));
    return;
  }
  const objects = list('object');
  const spawns = list('spawn');
  ui.count.textContent = String(objects.length + spawns.length);
  ui.objects.append(row('Scene settings', '◇', selection === null, () => select(null), '#ffb15f'));
  const root = element('div', 'tree-children');
  const rows = new Map(objects.map(object => [object.id, entityRow(object, 'object')]));
  const children = new Map();
  const ids = new Set(rows.keys());
  for (const object of objects) {
    const parent = ids.has(object.parent) ? object.parent : null;
    if (!children.has(parent)) children.set(parent, []);
    children.get(parent).push(object.id);
  }
  const seen = new Set();
  const stack = [{ ids: children.get(null) ?? [], container: root }, { ids: objects.map(object => object.id), container: root }];
  // Rooted trees first, then show any invalid parent cycles so their properties remain editable.
  stack.reverse();
  while (stack.length) {
    const { ids, container } = stack.pop();
    for (const id of ids) {
      if (seen.has(id)) continue;
      seen.add(id);
      container.append(rows.get(id));
      const descendants = children.get(id);
      if (!descendants?.length) continue;
      const child = element('div', 'tree-children');
      container.append(child);
      stack.push({ ids: descendants, container: child });
    }
  }
  for (const spawn of spawns) root.append(entityRow(spawn, 'spawn'));
  ui.objects.append(root);
}

function renderInspector() {
  const target = selectedObject();
  const panel = ui.properties;
  const open = [...panel.querySelectorAll('details[open]')].map(details => details.dataset.name);
  panel.replaceChildren();
  panel.className = scene ? '' : 'empty';
  if (!scene) {
    panel.textContent = 'Select a scene to inspect its settings.';
    return;
  }
  if (!target) {
    panel.append(heading('Scene settings', current.file));
    jsonField('Scene properties', scene.properties ?? {}, next => {
      commit(data => { data.properties = next; });
    }, panel);
    if (Array.isArray(scene.transitions) && scene.transitions.length) {
      const group = detailsGroup('Transitions', open, panel);
      jsonField('Transition list', scene.transitions, next => {
        commit(data => { data.transitions = next; });
      }, group, Array.isArray);
    }
    return;
  }

  const spawn = selection.type === 'spawn';
  const resolved = spawn ? { position: vector(target.position) } : resolveObject(target, prefabs);
  const color = colorFor(spawn ? 'spawn' : resolved.kind);
  panel.append(heading(target.id, [spawn ? 'Spawn' : resolved.kind || 'Object', target.prefab && `Prefab · ${target.prefab}`]
    .filter(Boolean).join(' / '), color));
  const transforms = spawn ? [['position', 'Position']] : [
    ['position', 'Position'], ['rotation', 'Rotation (rad)'], ['scale', 'Scale'],
  ];
  for (const [key, label] of transforms) {
    const group = element('fieldset', 'group');
    group.append(element('legend', '', label));
    const fields = element('div', 'axis-fields');
    resolved[key].forEach((value, axis) => {
      const field = element('label', '', axisName[axis]);
      const input = element('input', '');
      input.type = 'number';
      input.step = 'any';
      input.value = String(value);
      input.setAttribute('aria-label', `${label} ${axisName[axis]}`);
      const inherited = !target[key];
      if (inherited) input.title = 'Inherited or default value. Editing creates a local override.';
      input.addEventListener('change', () => {
        const current = selectedObject();
        const next = spawn ? vector(current.position) : resolveObject(current, prefabs)[key];
        if (!Number.isFinite(input.valueAsNumber) || busy) {
          input.value = String(next[axis]);
          return;
        }
        if (input.valueAsNumber === next[axis]) return;
        next[axis] = input.valueAsNumber;
        commit(data => { selectedObject(data)[key] = next; }, { keepInspector: true });
      });
      field.append(input);
      fields.append(field);
    });
    group.append(fields);
    panel.append(group);
  }

  if (spawn) return;
  const source = detailsGroup('Object references', open, panel);
  selectField('Parent', target.parent, list('object').map(item => item.id).filter(id => id !== target.id),
    'Scene root', 'parent', source);
  selectField('Prefab', target.prefab, [...prefabs.keys()], 'None', 'prefab', source);
  selectField('Asset', target.asset, project.assets.map(asset => asset.id),
    resolved.asset && !target.asset ? `Inherited · ${resolved.asset}` : 'Inherit / none', 'asset', source);
  const kind = element('label', 'field', 'Kind override');
  const input = element('input', '');
  input.value = target.kind ?? '';
  input.placeholder = resolved.kind ?? 'Inherit';
  input.addEventListener('change', () => setField('kind', input.value));
  kind.append(input);
  source.append(kind);

  const properties = detailsGroup('Property overrides', open, panel);
  jsonField('Instance properties', target.properties ?? {}, next => {
    commit(data => { selectedObject(data).properties = next; });
  }, properties);
  const inherited = Object.keys(resolved.properties).filter(key => !Object.hasOwn(target.properties ?? {}, key));
  if (inherited.length) {
    const text = JSON.stringify(Object.fromEntries(inherited.map(key => [key, resolved.properties[key]])), null, 2);
    properties.append(element('pre', 'inherited-values', text));
  }
}

function heading(title, subtitle, color) {
  const node = element('div', 'entity-heading');
  const lead = element('h3', '', title);
  if (color) lead.style.color = color;
  node.append(lead, element('p', '', subtitle));
  return node;
}

function detailsGroup(label, open, panel) {
  const details = element('details', '');
  details.dataset.name = label;
  details.open = open.includes(label);
  details.append(element('summary', '', label));
  panel.append(details);
  return details;
}

function jsonField(label, value, apply, panel, accept = value => value && typeof value === 'object' && !Array.isArray(value)) {
  const field = element('label', 'field', label);
  const area = element('textarea', '');
  area.rows = 5;
  area.spellcheck = false;
  area.value = JSON.stringify(value, null, 2);
  field.append(area);
  const button = element('button', '', 'Apply');
  button.type = 'button';
  button.disabled = true;
  area.addEventListener('input', () => { button.disabled = false; });
  button.addEventListener('click', () => {
    try {
      const next = JSON.parse(area.value, (field, value, context) => {
        if (typeof value === 'number' && (!Number.isFinite(value) ||
            (!Number.isSafeInteger(value) && /^-?\d+$/u.test(context?.source ?? String(value))))) {
          throw new Error(`Field ${field} has a number outside the editor’s supported precision.`);
        }
        return value;
      });
      if (!accept(next)) throw new Error(`${label} requires a JSON ${Array.isArray(value) ? 'array' : 'object'}.`);
      apply(next);
      button.disabled = true;
    } catch (error) {
      status(error.message, 'error');
      area.focus();
    }
  });
  panel.append(field, button);
}

function selectField(label, value, values, placeholder, field, panel) {
  const group = element('label', 'field', label);
  const select = element('select', '');
  select.append(new Option(placeholder, ''));
  for (const option of new Set([...values, value].filter(option => typeof option === 'string' && option))) {
    select.append(new Option(option, option));
  }
  select.value = value ?? '';
  select.addEventListener('change', () => setField(field, select.value));
  group.append(select);
  panel.append(group);
}

function setField(key, value) {
  commit(data => {
    const target = selectedObject(data);
    if (value) target[key] = value;
    else delete target[key];
  });
}

function draw() {
  preview.setData(previewData(scene, prefabs), selection);
}

function render({ keepInspector = false } = {}) {
  renderScenes();
  renderTree();
  if (!keepInspector) renderInspector();
  draw();
  ui['scene-title'].textContent = current?.id ?? 'Scene preview';
  ui['scene-path'].textContent = current?.file ?? '';
  ui['empty-preview'].hidden = Boolean(scene);
  ui['empty-preview'].textContent = current?.error ? 'Scene could not be read' : 'Select a scene to start editing';
  updateControls();
}

function select(next) {
  selection = next;
  renderTree();
  renderInspector();
  draw();
}

function openScene(entry, { force = false, fit = true } = {}) {
  if (!force && (busy || drag || entry.id === current?.id)) return;
  if (!force && dirty() && !window.confirm('Discard unsaved changes to this scene?')) return;
  current = entry;
  scene = entry.data && typeof entry.data === 'object' && !Array.isArray(entry.data) ? structuredClone(entry.data) : null;
  baseline = JSON.stringify(scene);
  undo = [];
  redo = [];
  conflict = false;
  if (fit || !selectedObject()) selection = null;
  if (fit) {
    const data = previewData(scene, prefabs);
    const is3D = !data.ground.length && (
      [...data.objects, ...data.spawns].some(item => item.position[2] !== 0 || item.rotation?.[1] !== 0) ||
      data.objects.some(item => item.kind === 'mesh' || /\.(rmodel|glb)$/u.test(project.assets.find(asset => asset.id === item.asset)?.path ?? ''))
    );
    ui.view.value = is3D ? 'XZ' : 'XY';
  }
  render();
  if (fit) setView();
  status(entry.error ?? (scene ? 'Scene loaded' : 'Scene data must be a JSON object'), scene ? '' : 'error');
}

function setView() {
  preview.setMode(ui.view.value);
  const [a, b] = { XY: ['X', 'Y'], XZ: ['X', 'Z'], ZY: ['Z', 'Y'] }[ui.view.value];
  ui.axes.textContent = `${a} →   ${b} ${ui.view.value === 'ZY' ? '↑' : '↓'}`;
}

function remember(previous) {
  undo.push(previous);
  if (undo.length > historyLimit) undo.shift();
  redo = [];
}

function changed(options) {
  render(options);
  if (conflict) status('Scene changed on disk. Reload to discard local edits.', 'warning');
  else status(dirty() ? 'Unsaved changes' : 'Scene matches saved version', dirty() ? 'warning' : '');
}

function commit(edit, options) {
  if (!scene || busy || drag) return;
  const next = structuredClone(scene);
  edit(next);
  if (JSON.stringify(next) === JSON.stringify(scene)) return;
  remember(scene);
  scene = next;
  changed(options);
}

function travel(from, to) {
  if (!from.length || busy || drag) return;
  to.push(scene);
  scene = from.pop();
  changed();
}

function diagnostic(summary, detail) {
  const node = element('div', 'diagnostic');
  const label = element('code', '', summary);
  node.append(label, element('div', '', detail));
  return node;
}

function renderDiagnostics() {
  const entries = [];
  const errors = [project?.index, ...(project?.scenes ?? []), ...(project?.prefabs ?? []), ...(project?.assets ?? [])];
  for (const entry of errors) {
    if (entry?.error) entries.push(diagnostic(entry.file ?? entry.path ?? 'Index entry', entry.error));
  }
  for (const entry of report?.diagnostics ?? []) {
    entries.push(diagnostic([entry.file, entry.field].filter(Boolean).join(' · '), entry.message));
  }
  for (const asset of report?.assets ?? []) {
    if (asset.status !== 'current') {
      entries.push(diagnostic(asset.id, `${asset.status} · ${[[asset.source, asset.environment].filter(Boolean).join(' + '), asset.artifact].filter(Boolean).join(' → ')}`));
    }
  }
  for (const path of changedAssets) entries.push(diagnostic(path, 'Changed on disk. Validate or reimport to update asset status.'));
  ui['diagnostic-count'].textContent = entries.length ? String(entries.length) : '';
  ui.diagnostics.replaceChildren(...(entries.length ? entries : [
    diagnostic(report ? 'Level check' : 'Project files', report ? 'No diagnostics reported.' : 'Run Validate for an engine report.'),
  ]));
}

function showDiagnostics(show) {
  ui.diagnostics.hidden = !show;
  ui['diagnostics-toggle'].setAttribute('aria-expanded', show);
}

async function engineCommand(command) {
  report = await request(`/api/${command}`, {});
  changedAssets.clear();
  renderDiagnostics();
  const issue = !report.passed || (report.diagnostics?.length ?? 0) > 0;
  const affected = report.assets?.some(asset => asset.status !== 'current');
  if (issue || affected) showDiagnostics(true);
  return !issue;
}

async function runCommand(command) {
  if (busy || drag) return;
  busy = true;
  updateControls();
  const suffix = dirty() ? ' using files on disk' : '';
  status(command === 'reimport' ? 'Reimporting assets…' : `Validating${suffix}…`);
  try {
    const okay = await engineCommand(command);
    if (command === 'reimport') await poll({ reimported: true });
    status(`${okay ? (command === 'reimport' ? 'Reimport complete' : 'Validation passed') : 'See diagnostics'}${suffix}`,
      okay ? 'success' : 'error');
  } catch (error) {
    status(error.message, 'error');
  } finally {
    busy = false;
    updateControls();
  }
}

async function save() {
  if (busy || drag || conflict || !dirty()) return;
  busy = true;
  updateControls();
  status('Saving scene…');
  try {
    const saved = await request('/api/scene', {
      id: current.id, file: current.file, expectedRevision: current.revision, scene,
    });
    current = { ...current, ...saved, data: structuredClone(scene) };
    baseline = JSON.stringify(scene);
    status('Saved. Validating project…');
    const okay = await engineCommand('check');
    status(okay ? 'Saved and validated' : 'Saved with diagnostics', okay ? 'success' : 'warning');
  } catch (error) {
    if (error.status === 409 && /changed|reload/iu.test(error.message)) conflict = true;
    status(error.message, 'error');
  } finally {
    busy = false;
    updateControls();
  }
}

async function poll({ reimported = false, forceReload = false } = {}) {
  if (polling || drag || (busy && !reimported)) return;
  polling = true;
  try {
    const next = await request('/api/project');
    if (drag || (busy && !reimported)) return;
    const previous = project;
    project = next;
    prefabs = new Map(project.prefabs.filter(entry => entry.data && typeof entry.id === 'string').map(entry => [entry.id, entry.data]));
    ui.project.textContent = project.name;
    const indexed = project.scenes.find(entry => entry.id === current?.id);
    if (!current) {
      const start = project.scenes.find(entry => entry.id === project.index.data?.start?.scene) ?? project.scenes[0];
      if (start) openScene(start, { force: true });
      else render();
      if (!previous) status(project.index.error ?? 'Project connected', project.index.error ? 'error' : 'success');
    } else if (forceReload || indexed?.revision !== current.revision || indexed?.file !== current.file || indexed?.error !== current.error) {
      if (!forceReload && dirty()) {
        conflict = true;
        status('Scene changed on disk. Reload to discard local edits.', 'warning');
      } else if (indexed) {
        openScene(indexed, { force: true, fit: forceReload });
        status(indexed.error ?? 'Reloaded scene from disk', indexed.error ? 'error' : 'success');
      } else {
        current = null;
        scene = null;
        selection = null;
        undo = [];
        redo = [];
        conflict = false;
        render();
        status('The current scene was removed from the index.', 'warning');
      }
    }
    if (previous && !reimported) {
      const assets = new Map(previous.assets.map(asset => [asset.id, asset]));
      for (const asset of next.assets) {
        const old = assets.get(asset.id);
        const watched = [['source', 'sourceStamp'], ['path', 'artifactStamp'], ['environment', 'environmentStamp']];
        for (const [path, stamp] of watched) {
          if (asset[path] && (old?.[path] !== asset[path] || old?.[stamp] !== asset[stamp])) changedAssets.add(asset[path]);
        }
        assets.delete(asset.id);
      }
      for (const asset of assets.values()) if (asset.path) changedAssets.add(asset.path);
      if (changedAssets.size && !conflict && !dirty()) status('Asset files changed on disk', 'warning');
    }
    if (JSON.stringify(previous?.scenes.map(({ id, file, error }) => [id, file, error])) !==
        JSON.stringify(next.scenes.map(({ id, file, error }) => [id, file, error]))) renderScenes();
    if (previous && JSON.stringify(previous.prefabs) !== JSON.stringify(next.prefabs)) {
      renderTree();
      renderInspector();
      draw();
    }
    if (project.index.error) showDiagnostics(true);
    renderDiagnostics();
    updateControls();
  } catch (error) {
    status(error.message, 'error');
  } finally {
    polling = false;
  }
}

const snapStep = data => data.ground.length ? Math.max(.001, data.tileSize / 2) : .25;
const pointerOrientation = () => preview.mode === 'ZY' ? -1 : 1;

ui.preview.addEventListener('pointerdown', event => {
  if (event.button !== 0 || busy || drag || !scene) return;
  const point = preview.localPoint(event);
  const hit = preview.hitTest(...point);
  if (!hit || event.altKey) {
    drag = { type: 'pan', pointer: event.pointerId, point, camera: { ...preview.camera } };
    ui.preview.setPointerCapture(event.pointerId);
    updateControls();
    return;
  }
  select({ type: hit.type, id: hit.id });
  drag = { type: 'move', pointer: event.pointerId, point, data: preview.data, original: scene, didMove: false };
  ui.preview.setPointerCapture(event.pointerId);
  updateControls();
});
ui.preview.addEventListener('pointermove', event => {
  const point = preview.localPoint(event);
  if (!drag) {
    ui.preview.style.cursor = preview.hitTest(...point) ? 'move' : 'grab';
    return;
  }
  if (event.pointerId !== drag.pointer) return;
  const dx = point[0] - drag.point[0];
  const dy = point[1] - drag.point[1];
  const scale = preview.camera.scale;
  if (drag.type === 'pan') {
    preview.camera.u = drag.camera.u - dx / scale;
    preview.camera.v = drag.camera.v - dy / scale;
    preview.paint();
    return;
  }
  if (!drag.didMove && Math.hypot(dx, dy) < 3) return;
  drag.didMove = true;
  const next = moveInView(drag.data, selection, preview.mode, [dx / scale, pointerOrientation() * dy / scale],
    ui.snap.checked && snapStep(drag.data));
  if (!next) {
    status('The parent transform cannot be inverted.', 'error');
    return;
  }
  scene = structuredClone(drag.original);
  selectedObject().position = next;
  draw();
});
function finishDrag(event, canceled) {
  if (!drag || event.pointerId !== drag.pointer) return;
  const previous = drag;
  drag = null;
  if (previous.type === 'move') {
    if (canceled) scene = previous.original;
    else if (JSON.stringify(previous.original) !== JSON.stringify(scene)) remember(previous.original);
    changed();
  } else updateControls();
}
ui.preview.addEventListener('pointerup', event => finishDrag(event, false));
ui.preview.addEventListener('pointercancel', event => finishDrag(event, true));
ui.preview.addEventListener('lostpointercapture', event => finishDrag(event, true));
ui.preview.addEventListener('wheel', event => {
  event.preventDefault();
  if (!drag) preview.zoom(preview.localPoint(event), Math.exp(Math.max(-150, Math.min(150, -event.deltaY)) * .002));
}, { passive: false });
ui.preview.addEventListener('keydown', event => {
  const directions = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
  if (!directions[event.key] || !selectedObject() || busy || drag) return;
  event.preventDefault();
  const step = snapStep(preview.data);
  const direction = directions[event.key].map((value, axis) => value * step * (axis ? pointerOrientation() : 1));
  const next = moveInView(preview.data, selection, preview.mode, direction, ui.snap.checked && step);
  if (next) commit(data => { selectedObject(data).position = next; });
});

for (const [value, label] of [['XY', 'XY'], ['XZ', 'XZ'], ['ZY', 'ZY']]) ui.view.append(new Option(label, value));
ui.view.addEventListener('change', setView);
ui.fit.addEventListener('click', () => preview.fit());
ui.undo.addEventListener('click', () => travel(undo, redo));
ui.redo.addEventListener('click', () => travel(redo, undo));
ui.save.addEventListener('click', save);
ui.check.addEventListener('click', () => runCommand('check'));
ui.reimport.addEventListener('click', () => runCommand('reimport'));
ui.reload.addEventListener('click', () => {
  if (!dirty() || window.confirm('Discard unsaved changes and reload the scene from disk?')) poll({ forceReload: true });
});
ui['diagnostics-toggle'].addEventListener('click', () => showDiagnostics(ui.diagnostics.hidden));
window.addEventListener('beforeunload', event => {
  if (!dirty()) return;
  event.preventDefault();
  event.returnValue = '';
});
window.addEventListener('keydown', event => {
  if (!(event.metaKey || event.ctrlKey)) return;
  const key = event.key.toLowerCase();
  if (key === 's') {
    event.preventDefault();
    save();
  } else if (!event.target.matches?.('input, textarea, select') && (key === 'z' || key === 'y')) {
    event.preventDefault();
    if (event.shiftKey || key === 'y') travel(redo, undo);
    else travel(undo, redo);
  }
});

poll();
setInterval(poll, 1500);
