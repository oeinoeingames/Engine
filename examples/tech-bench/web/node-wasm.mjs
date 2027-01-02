// Runs the web build's wasm under Node, with the browser services stubbed.
import { readFileSync } from 'node:fs';
const mode = +process.argv[3] || 0;
const module = await WebAssembly.compile(readFileSync(process.argv[2]));
const UNWIND = Symbol('unwind');
let memory, app;
const text = (p, n) => new TextDecoder().decode(new Uint8Array(memory.buffer, p, n).slice());
const imports = {};
for (const { module: m, name } of WebAssembly.Module.imports(module)) (imports[m] ||= {})[name] = () => 0;
Object.assign(imports.env, {
  engine_ticks_ns: () => BigInt(Math.round(performance.now() * 1e6)),
  engine_random_seed: () => 1n,
  engine_log: (p, n) => console.error(text(p, n)),
  engine_host_run: (a) => { app = a; throw UNWIND; },
});
let done = false;
imports.bench = { mode: () => mode, report: (p, n) => { const s = text(p, n); console.log(s); if (s === 'done') done = true; } };
const { exports } = await WebAssembly.instantiate(module, imports);
memory = exports.memory;
exports.engine_web_init?.();
exports.engine_web_gpu_quads?.(1);
const events = memory.grow(1) * 65536, frame = events + 64 * 16;
try { exports.main(0, 0); } catch (e) { if (e !== UNWIND) throw e; }
const view = new DataView(memory.buffer);
const state = view.getUint32(app + 8, true);
const update = exports.__indirect_function_table.get(view.getUint32(app + 16, true));
for (let i = 1; !done && i < (mode ? 430 : 2000); ++i) {
  new Uint8Array(memory.buffer, frame, 408).fill(0);
  if (update(state, BigInt(Math.round(i * 1e9 / 60)), events, 0, 1, frame) <= 0) break;
}
