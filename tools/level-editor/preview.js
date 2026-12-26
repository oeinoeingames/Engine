const ZERO = [0, 0, 0];
const ONE = [1, 1, 1];
const IDENTITY = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];

export const axes = { XY: [0, 1], XZ: [0, 2], ZY: [2, 1] };
export const axisName = ['X', 'Y', 'Z'];
const palette = {
  spawn: '#8bc8ad', ruin: '#b4b8b2', ember: '#ffd084', gate: '#e4a3e4',
  waystone: '#9cccca', solid: '#9baabb', mesh: '#9aa8d8', receiver: '#aee7d4',
  exit: '#e0b3f1', tilemap: '#8ab684',
};

export function colorFor(kind) {
  return palette[kind] || '#aac4e6';
}

export function vector(value, fallback = ZERO) {
  return Array.isArray(value) ? fallback.map((component, index) =>
    Number.isFinite(value[index]) ? value[index] : component) : [...fallback];
}

function propertyObject(value) {
  return value && typeof value === 'object' && !Array.isArray(value);
}

function mergeProperties(base, overrides) {
  return Object.fromEntries([
    ...Object.entries(base),
    ...Object.entries(propertyObject(overrides) ? overrides : {}).map(([key, value]) => [
      key, propertyObject(base[key]) && propertyObject(value) ? mergeProperties(base[key], value) : value,
    ]),
  ]);
}

export function resolveObject(object, prefabs) {
  const seen = new Set();
  const chain = [];
  for (let id = object.prefab; id && !seen.has(id);) {
    seen.add(id);
    const prefab = prefabs.get(id);
    if (!prefab) break;
    chain.unshift(prefab);
    id = prefab.extends;
  }
  const merged = { kind: 'object' };
  let properties = {};
  for (const item of [...chain, object]) {
    for (const field of ['kind', 'position', 'rotation', 'scale', 'asset']) {
      if (item[field] !== undefined && item[field] !== null) merged[field] = item[field];
    }
    properties = mergeProperties(properties, item.properties);
  }
  Object.assign(merged, { id: object.id, parent: object.parent, properties });
  merged.position = vector(merged.position);
  merged.rotation = vector(merged.rotation);
  merged.scale = vector(merged.scale, ONE);
  return merged;
}

function dot(left, right) {
  return left.reduce((sum, value, index) => sum + value * right[index], 0);
}

function apply(matrix, vector) {
  return matrix.map(row => dot(row, vector));
}

function multiply(left, right) {
  return left.map(row => right[0].map((_, index) => dot(row, right.map(row => row[index]))));
}

function add(a, b) {
  return a.map((value, index) => value + b[index]);
}

function transformBasis({ rotation, scale }) {
  const [x, y, z] = rotation;
  const [cx, cy, cz] = [Math.cos(x), Math.cos(y), Math.cos(z)];
  const [sx, sy, sz] = [Math.sin(x), Math.sin(y), Math.sin(z)];
  const basis = [
    [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
    [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
    [-sy, cy * sx, cy * cx],
  ];
  return basis.map(row => row.map((value, axis) => value * scale[axis]));
}

function resolvedTransforms(objects) {
  const byId = new Map(objects.map(object => [object.id, object]));
  const output = new Map();
  const visiting = new Set();
  const identity = { basis: IDENTITY, position: ZERO };

  // Walk each parent chain iteratively so a deep authored hierarchy still previews.
  for (const object of objects) {
    let node = object;
    const chain = [];
    while (node && !output.has(node.id) && !visiting.has(node.id)) {
      chain.push(node);
      visiting.add(node.id);
      node = byId.get(node.parent);
    }
    let parent = output.get(node?.id) ?? identity;
    while (chain.length) {
      node = chain.pop();
      parent = {
        parentBasis: parent.basis,
        basis: multiply(parent.basis, transformBasis(node)),
        position: add(parent.position, apply(parent.basis, node.position)),
      };
      output.set(node.id, parent);
      visiting.delete(node.id);
    }
  }
  return output;
}

export function previewData(scene, prefabs) {
  const objects = (Array.isArray(scene?.objects) ? scene.objects : [])
    .filter(object => typeof object?.id === 'string')
    .map(object => resolveObject(object, prefabs));
  const transforms = resolvedTransforms(objects);
  const spawns = (Array.isArray(scene?.spawns) ? scene.spawns : [])
    .filter(spawn => typeof spawn?.id === 'string')
    .map(spawn => ({ ...spawn, position: vector(spawn.position), kind: 'spawn' }));
  const ground = Array.isArray(scene?.properties?.ground) && scene.properties.ground.every(row => typeof row === 'string')
    ? scene.properties.ground : [];
  const decor = Array.isArray(scene?.properties?.decor) ? scene.properties.decor : [];
  const tileSize = Number(scene?.properties?.tile_size);
  return { objects, spawns, transforms, ground, decor, tileSize: tileSize > 0 ? tileSize : 16 };
}

function extent(object) {
  const collider = object.properties?.collider;
  const size = object.properties?.size;
  if (Array.isArray(collider)) return vector(collider).map(Math.abs);
  if (Array.isArray(size)) return vector(size).map(value => Math.abs(value) / 2);
  return null;
}

function corners(object, transform) {
  const half = extent(object);
  if (!half) return [];
  return [-1, 1].flatMap(x => [-1, 1].flatMap(y => [-1, 1].map(z => {
    const offset = apply(transform.basis, [x * half[0], y * half[1], z * half[2]]);
    return add(transform.position, offset);
  })));
}

export function moveInView(data, selection, mode, displacement, snap) {
  const isObject = selection.type === 'object';
  const selected = (isObject ? data.objects : data.spawns).find(item => item.id === selection.id);
  if (!selected) return null;
  const transform = isObject ? data.transforms.get(selected.id) : null;
  const [a, b] = axes[mode];
  const world = [...(transform?.position ?? selected.position)];
  const delta = [...ZERO];
  for (const [index, axis] of [a, b].entries()) {
    const target = world[axis] + displacement[index];
    delta[axis] = (snap ? Math.round(target / snap) * snap : target) - world[axis];
  }
  const [r, s, t] = transform?.parentBasis ?? IDENTITY;
  const cross = (x, y) => [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
  const first = cross(s, t);
  const determinant = dot(r, first);
  if (Math.abs(determinant) < 1e-10) return null;
  const columns = [first, cross(t, r), cross(r, s)];
  const change = first.map((_, index) => dot(columns.map(column => column[index]), delta) / determinant);
  return add(selected.position, change).map(value => Number(value.toFixed(5)));
}

const terrain = { '~': '#263a42', g: '#394b39', m: '#424d38', p: '#645847', s: '#53585a' };
const decoration = { r: '#728474', b: '#a19f89', f: '#b5a080' };

function hull(points) {
  const sorted = [...points].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const cross = (a, b, c) => (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
  const chain = (points) => {
    const result = [];
    for (const point of points) {
      while (result.length > 1 && cross(result.at(-2), result.at(-1), point) <= 0) result.pop();
      result.push(point);
    }
    return result.slice(0, -1);
  };
  return [...chain(sorted), ...chain(sorted.reverse())];
}

export class Preview {
  constructor(canvas, zoomLabel) {
    this.canvas = canvas;
    this.context = canvas.getContext('2d');
    this.zoomLabel = zoomLabel;
    this.camera = { u: 0, v: 0, scale: 1 };
    this.mode = 'XY';
    this.hits = [];
    this.setData(previewData(null, new Map()), null);
    this.observer = new ResizeObserver(() => this.paint());
    this.observer.observe(canvas);
  }

  setData(data, selection) {
    this.data = data;
    this.selection = selection;
    this.paint();
  }

  setMode(mode) {
    this.mode = mode;
    this.fit();
  }

  localPoint(event) {
    const rect = this.canvas.getBoundingClientRect();
    return [event.clientX - rect.left, event.clientY - rect.top];
  }

  project(position) {
    const [a, b] = axes[this.mode];
    return [position[a], position[b] * (this.mode === 'ZY' ? -1 : 1)];
  }

  screen(point) {
    const { u, v, scale } = this.camera;
    return [(point[0] - u) * scale + this.canvas.clientWidth / 2,
      (point[1] - v) * scale + this.canvas.clientHeight / 2];
  }

  world(x, y) {
    const { u, v, scale } = this.camera;
    return [(x - this.canvas.clientWidth / 2) / scale + u,
      (y - this.canvas.clientHeight / 2) / scale + v];
  }

  fit() {
    const { objects, spawns, transforms, ground, tileSize } = this.data;
    const points = objects.flatMap(object => {
      const transform = transforms.get(object.id);
      return [transform.position, ...corners(object, transform)];
    });
    for (const spawn of spawns) points.push(spawn.position);
    if (this.mode === 'XY' && ground.length) {
      points.push(ZERO, [ground.reduce((width, row) => Math.max(width, row.length), 0) * tileSize, ground.length * tileSize, 0]);
    }
    const projected = points.length ? points.map(position => this.project(position)) : [[-1, -1], [1, 1]];
    const bounds = projected.reduce(([left, top, right, bottom], [u, v]) =>
      [Math.min(left, u), Math.min(top, v), Math.max(right, u), Math.max(bottom, v)],
    [Infinity, Infinity, -Infinity, -Infinity]);
    const [left, top, right, bottom] = bounds;
    const scale = Math.max(.001, Math.min(
      Math.max(100, this.canvas.clientWidth - 105) / Math.max(2, right - left),
      Math.max(100, this.canvas.clientHeight - 105) / Math.max(2, bottom - top), 100));
    this.fitScale = scale;
    this.camera = { u: (left + right) / 2, v: (top + bottom) / 2, scale };
    this.paint();
  }

  zoom(point, factor) {
    const from = this.world(...point);
    const scale = this.camera.scale * factor;
    this.camera.scale = Math.min((this.fitScale ?? 1) * 40, Math.max((this.fitScale ?? 1) / 5, scale));
    const to = this.world(...point);
    this.camera.u += from[0] - to[0];
    this.camera.v += from[1] - to[1];
    this.paint();
  }

  paint() {
    const width = this.canvas.clientWidth;
    const height = this.canvas.clientHeight;
    if (!width || !height) return;
    const dpr = window.devicePixelRatio || 1;
    const pixelWidth = Math.round(width * dpr);
    const pixelHeight = Math.round(height * dpr);
    if (this.canvas.width !== pixelWidth || this.canvas.height !== pixelHeight) {
      this.canvas.width = pixelWidth;
      this.canvas.height = pixelHeight;
    }
    const ctx = this.context;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);
    const leftTop = this.world(0, 0);
    const rightBottom = this.world(width, height);
    const scale = this.camera.scale;
    const ideal = 55 / scale;
    const unit = 10 ** Math.floor(Math.log10(ideal));
    const step = [1, 2, 5, 10].find(value => value * unit >= ideal) * unit;
    this.paintTiles(leftTop, rightBottom);
    this.paintGrid(width, height, leftTop, rightBottom, step);
    this.paintObjects();
    this.zoomLabel.textContent = this.fitScale ? `${Math.round(scale / this.fitScale * 100)}%` : '';
  }

  paintTiles(leftTop, rightBottom) {
    const { ground, decor, tileSize } = this.data;
    if (this.mode !== 'XY' || !ground.length) return;
    const ctx = this.context;
    const length = tileSize * this.camera.scale;
    const startX = Math.max(0, Math.floor(leftTop[0] / tileSize));
    const startY = Math.max(0, Math.floor(leftTop[1] / tileSize));
    const endY = Math.min(ground.length, Math.ceil(rightBottom[1] / tileSize));
    const stride = Math.max(1, Math.ceil(1 / length));
    for (let y = startY; y < endY; y += stride) {
      const endX = Math.min(ground[y].length, Math.ceil(rightBottom[0] / tileSize));
      for (let x = startX; x < endX; x += stride) {
        const [u, v] = this.screen([x * tileSize, y * tileSize]);
        ctx.fillStyle = terrain[ground[y][x]] || '#454b49';
        ctx.fillRect(u, v, length * stride + .2, length * stride + .2);
        const detail = typeof decor[y] === 'string' && decoration[decor[y][x]];
        if (detail && length > 6) {
          ctx.fillStyle = detail;
          ctx.fillRect(u + length * .35, v + length * .35, length * .3, length * .3);
        }
      }
    }
  }

  paintGrid(width, height, leftTop, rightBottom, step) {
    const ctx = this.context;
    ctx.font = '10px monospace';
    for (const axis of [0, 1]) {
      for (let value = Math.ceil(leftTop[axis] / step) * step; value < rightBottom[axis]; value += step) {
        const coordinate = this.screen(axis === 0 ? [value, 0] : [0, value])[axis];
        const isOrigin = Math.abs(value) < step / 2;
        ctx.strokeStyle = isOrigin ? '#777d8885' : '#777d8840';
        ctx.beginPath();
        if (axis === 0) {
          ctx.moveTo(coordinate, 0);
          ctx.lineTo(coordinate, height);
        } else {
          ctx.moveTo(0, coordinate);
          ctx.lineTo(width, coordinate);
        }
        ctx.stroke();
        ctx.fillStyle = '#b9b6b1';
        const shown = axis === 1 && this.mode === 'ZY' ? -value : value;
        const label = Number(shown.toPrecision(4)).toString();
        if (axis === 0 && coordinate > 24) ctx.fillText(label, coordinate + 3, 13);
        if (axis === 1 && coordinate > 22) ctx.fillText(label, 4, coordinate - 3);
      }
    }
  }

  paintObjects() {
    const { objects, spawns, transforms } = this.data;
    const ctx = this.context;
    this.hits = [];
    for (const [type, entries] of [['object', objects], ['spawn', spawns]]) {
      for (const object of entries) {
        const transform = type === 'object' ? transforms.get(object.id) : { position: object.position };
        const point = this.screen(this.project(transform.position));
        const shape = type === 'object' ? hull(corners(object, transform).map(position => this.screen(this.project(position)))) : [];
        if (object.kind === 'tilemap' && this.selection?.id !== object.id) continue;
        const selected = this.selection?.id === object.id && this.selection.type === type;
        const tint = object.properties?.tint;
        const tinted = Array.isArray(tint) && tint.length === 3 && tint.every(value => Number.isFinite(value) && value >= 0 && value <= 1);
        const fromTint = tinted ? '#' + tint.map(value => Math.round(value * 207 + 48).toString(16).padStart(2, '0')).join('') : null;
        const color = selected ? '#ffb15f' : fromTint ?? colorFor(object.kind);
        const parent = transforms.get(object.parent);
        if (parent) {
          ctx.strokeStyle = '#c3c1be90';
          ctx.setLineDash([3, 5]);
          ctx.beginPath();
          ctx.moveTo(...this.screen(this.project(parent.position)));
          ctx.lineTo(...point);
          ctx.stroke();
          ctx.setLineDash([]);
        }
        this.drawObject(point, shape, object, type, color, selected);
        this.hits.push({ point, shape, id: object.id, type });
      }
    }
  }

  drawObject([x, y], shape, object, type, color, selected) {
    const ctx = this.context;
    if (shape.length > 1) {
      ctx.beginPath();
      ctx.moveTo(...shape[0]);
      for (const point of shape.slice(1)) ctx.lineTo(...point);
      ctx.closePath();
      ctx.fillStyle = `${color}35`;
      ctx.fill();
      ctx.strokeStyle = `${color}aa`;
      ctx.lineWidth = selected ? 2 : 1;
      ctx.stroke();
      ctx.lineWidth = 1;
    }
    ctx.beginPath();
    const radius = selected ? 6 : 4;
    if (type === 'spawn') {
      ctx.moveTo(x, y - 7); ctx.lineTo(x + 5, y + 4); ctx.lineTo(x - 5, y + 4); ctx.closePath();
    } else {
      ctx.arc(x, y, radius, 0, Math.PI * 2);
    }
    ctx.fillStyle = color;
    ctx.fill();
    ctx.strokeStyle = '#141618';
    ctx.stroke();
    if (selected) {
      ctx.strokeStyle = color;
      ctx.strokeRect(x - 10, y - 10, 20, 20);
    }
    if (selected || (shape.length < 3 && this.camera.scale >= (this.fitScale ?? 1) * .8)) {
      ctx.font = '11px monospace';
      ctx.strokeStyle = '#17191a';
      ctx.lineWidth = 3;
      ctx.strokeText(object.id, x + 10, y - 7);
      ctx.lineWidth = 1;
      ctx.fillStyle = color;
      ctx.fillText(object.id, x + 10, y - 7);
    }
  }

  hitTest(x, y) {
    const distances = this.hits.map(hit => [Math.hypot(x - hit.point[0], y - hit.point[1]), hit]);
    const nearest = distances.filter(([distance]) => distance <= 11).sort(([a], [b]) => a - b)[0];
    if (nearest) return nearest[1];
    return this.hits.findLast(({ shape }) => shape.length > 2 && shape.every((point, index) => {
      const next = shape[(index + 1) % shape.length];
      return (next[0] - point[0]) * (y - point[1]) - (next[1] - point[1]) * (x - point[0]) >= 0;
    }));
  }
}
