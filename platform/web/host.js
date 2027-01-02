// Browser implementation of include/engine_host.h for wasm32-unknown-unknown.
// One start() call owns one canvas and one WebAssembly instance.
const ABI = 9, RATE = 48000, MAX_INPUTS = 64, EVENT_BYTES = 16, FRAME_BYTES = 408;
const MAX_BLOCK = 1024;
// Main-thread mixing only: how far ahead of the output clock it mixes, in seconds.
const LEAD = 0.025, MAX_LEAD = 0.2;
// Mixer records copied to the worklet, as sized in runtime/audio/mixer.zig.
const COMMAND_BYTES = 40, MUSIC_BYTES = 24, STATUS_BYTES = 56;
const COMMANDS = 1024, MUSIC = 8192, STATIC_CLIPS = 32, DYNAMIC_CLIPS = 8192;
const A = {
    LANE_0: 0, CONFIRM: 4, BACK: 5, PAUSE: 6, TOGGLE_STAGE: 7, QUIT: 8, SUSPEND: 9, RESUME: 10,
    TOGGLE_WALL: 11, DIGIT_0: 12, CONTROL: 22, UP: 23, LEFT: 24, DOWN: 25, RIGHT: 26,
    TURN_LEFT: 27, TURN_RIGHT: 28,
};
const UI = {
    MOVE: 0x1000000, DOWN: 0x1000001, UP: 0x1000002, CANCEL: 0x1000003, LEFT: 0x1000004,
    RIGHT: 0x1000005, UPWARD: 0x1000006, DOWNWARD: 0x1000007, ACTIVATE: 0x1000008,
    RESIZE: 0x1000009, LOOK: 0x100000a,
};
const PHYSICAL = {
    KEY: 0x2000000, MOUSE: 0x2010000, BUTTON: 0x2020000, AXIS: 0x2030000,
    CONNECTED: 0x2040000, DISCONNECTED: 0x2050000, RESET: 0x2060000,
    POINTER: 0x2070000, POINTER_LEFT: 0x2080000,
    TOUCH_DOWN: 0x2090000, TOUCH_MOVE: 0x20a0000, TOUCH_UP: 0x20b0000, TOUCH_CANCEL: 0x20c0000,
    WHEEL: 0x20d0000,
};
const KEYS = 1, LOOK = 2, RAW = 4; // EngineKeypad
const CURSORS = ['default', 'pointer', 'text', 'crosshair', 'ew-resize', 'ns-resize', 'none'];
const RESOLUTIONS = ['0x0', '960x540', '1280x720', '1600x900', '1920x1080', '2560x1440', '3200x1800', '3840x2160'];

// KeyboardEvent.code to USB HID keyboard usages.
const HID = {
    Enter: 40, Escape: 41, Backspace: 42, Tab: 43, Space: 44, Minus: 45, Equal: 46, BracketLeft: 47,
    BracketRight: 48, Backslash: 49, Semicolon: 51, Quote: 52, Backquote: 53, Comma: 54, Period: 55,
    Slash: 56, CapsLock: 57, PrintScreen: 70, ScrollLock: 71, Pause: 72, Insert: 73, Home: 74,
    PageUp: 75, Delete: 76, End: 77, PageDown: 78, ArrowRight: 79, ArrowLeft: 80, ArrowDown: 81,
    ArrowUp: 82, NumLock: 83, NumpadDivide: 84, NumpadMultiply: 85, NumpadSubtract: 86, NumpadAdd: 87,
    NumpadEnter: 88, NumpadDecimal: 99, IntlBackslash: 100, ContextMenu: 101, NumpadEqual: 103,
    NumpadComma: 133, IntlRo: 135, IntlYen: 137, Lang1: 144, Lang2: 145, ControlLeft: 224,
    ShiftLeft: 225, AltLeft: 226, MetaLeft: 227, ControlRight: 228, ShiftRight: 229, AltRight: 230,
    MetaRight: 231,
};
for (let i = 0; i < 26; ++i) HID[`Key${String.fromCharCode(65 + i)}`] = 4 + i;
for (let i = 0; i < 10; ++i) {
    HID[`Digit${i}`] = 30 + (i + 9) % 10;
    HID[`Numpad${i}`] = 89 + (i + 9) % 10;
}
for (let i = 1; i <= 24; ++i) HID[`F${i}`] = i <= 12 ? 57 + i : 91 + i;

const SHARED_KEYS = {
    Enter: A.CONFIRM, NumpadEnter: A.CONFIRM, Escape: A.BACK, Space: A.PAUSE, Tab: A.TOGGLE_STAGE,
};
const LANE_KEYS = {
    ...SHARED_KEYS, KeyD: A.LANE_0, KeyF: A.LANE_0 + 1, KeyJ: A.LANE_0 + 2, KeyK: A.LANE_0 + 3,
    KeyW: A.TOGGLE_WALL,
};
// Same layouts as the desktop hosts: Macs use ,/kl;/iop/890 for 0/123/456/789.
function keypadKeys(mac) {
    const keys = {
        ...SHARED_KEYS, ControlLeft: A.CONTROL, ControlRight: A.CONTROL, KeyW: A.UP, KeyA: A.LEFT,
        KeyS: A.DOWN, KeyD: A.RIGHT, KeyQ: A.TURN_LEFT, KeyE: A.TURN_RIGHT, KeyF: A.TOGGLE_WALL,
        Backquote: A.TOGGLE_WALL,
    };
    const laptop = ['Comma', 'KeyK', 'KeyL', 'Semicolon', 'KeyI', 'KeyO', 'KeyP', 'Digit8', 'Digit9', 'Digit0'];
    for (let i = 0; i < 10; ++i) {
        keys[`Numpad${i}`] = A.DIGIT_0 + i;
        keys[mac ? laptop[i] : `Digit${i}`] = A.DIGIT_0 + i;
    }
    return keys;
}
const ARROWS = {ArrowLeft: UI.LEFT, ArrowRight: UI.RIGHT, ArrowUp: UI.UPWARD, ArrowDown: UI.DOWNWARD};
// Standard Gamepad API button order to EnginePhysicalPadButton.
const PAD_BUTTONS = [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13, 14, 15];

const clampInt16 = v => Math.max(-32767, Math.min(32767, Math.round(v)));
const pack = (x, y) => ((x & 0xffff) | ((y & 0xffff) << 16)) >>> 0;
// A 0..1 picture position, rounded up so it scales back to the same pixel.
const packPoint = (px, py) => {
    const axis = v => Math.max(0, Math.min(65535, Math.ceil(v * 65535)));
    return pack(axis(px), axis(py));
};
const ns = ms => BigInt(Math.max(0, Math.round(ms * 1e6)));
const UNWIND = Symbol('host::run entered the browser event loop');

// Shrink into a box and keep the aspect ratio.
function fit(width, height, aspectWidth, aspectHeight) {
    let w = width, h = height;
    if (width * aspectHeight > height * aspectWidth) w = Math.max(1, Math.floor(height * aspectWidth / aspectHeight));
    else h = Math.max(1, Math.floor(width * aspectHeight / aspectWidth));
    return [(width - w) >> 1, (height - h) >> 1, w, h];
}

// The bytes are kept for the audio worklet, which cannot receive a compiled module.
async function compile(source) {
    if (typeof source === 'string' || source instanceof URL) source = fetch(source);
    source = await source;
    if (source instanceof WebAssembly.Module) return {module: source, code: null};
    if (source instanceof Response) {
        if (!source.ok) throw new Error(`could not load ${source.url}: HTTP ${source.status}`);
        source = await source.arrayBuffer();
    }
    return {module: await WebAssembly.compile(source), code: source};
}
async function bytes(source) {
    if (typeof source === 'string' || source instanceof URL) source = fetch(source);
    source = await source;
    if (source instanceof Response) {
        if (!source.ok) throw new Error(`could not load ${source.url}: HTTP ${source.status}`);
        source = await source.arrayBuffer();
    }
    return source ? new Uint8Array(source) : new Uint8Array(0);
}

// A muted <video> that follows the game's clock (platform/video/video.c on other hosts).
// frame() returns 1 with a new picture, 0 to keep the last one and -1 for none.
class Movie {
    constructor(url, width, height) {
        this.width = width;
        this.height = height;
        this.time = this.moved = 0;
        this.drawn = -1; // media time of the picture the game holds
        this.decoded = 0;
        const el = this.element = document.createElement('video');
        el.muted = true;
        el.playsInline = true;
        el.preload = 'auto';
        el.crossOrigin = 'anonymous';
        el.addEventListener('error', () => {
            this.failed = true;
            console.warn(`Relay: cannot play video ${url}`, el.error?.message ?? '');
        });
        el.src = url;
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        this.context = canvas.getContext('2d', {alpha: false, willReadFrequently: true});
    }
    get duration() {
        return Number.isFinite(this.element.duration) ? this.element.duration : 0;
    }
    frame(time, out) {
        const el = this.element, now = performance.now();
        const jumped = time < this.time || time > this.time + 1;
        if (time !== this.time) this.moved = now;
        this.time = time;
        this.asked = true;
        if (this.failed) return -1;
        if (jumped) this.drawn = -1;
        if (!el.readyState) return -1; // no metadata yet
        const end = this.duration ? this.duration - 0.001 : Infinity;
        const target = Math.min(time, end);
        // The game clock moves in steps, so only a longer stop counts as paused.
        const running = now - this.moved < 150 && time < end;
        const drift = target - el.currentTime;
        if (!el.seeking && (Math.abs(drift) > (running ? 0.3 : 0.05) || (jumped && drift !== 0)))
            el.currentTime = target;
        if (running) {
            el.playbackRate = Math.min(1.1, Math.max(0.9, 1 + drift * 0.5));
            if (el.paused) el.play().catch(() => {});
        } else {
            this.pause();
        }
        if (el.seeking || el.readyState < 2) return this.drawn < 0 ? -1 : 0;
        if (el.currentTime === this.drawn) return 0;
        try {
            this.context.drawImage(el, 0, 0, this.width, this.height);
            out().set(this.context.getImageData(0, 0, this.width, this.height).data);
        } catch (error) {
            // A page opened from disk may not read the pixels.
            console.warn('Relay: cannot read video pixels', error);
            this.failed = true;
            return -1;
        }
        this.drawn = el.currentTime;
        ++this.decoded;
        return 1;
    }
    pause() {
        if (!this.element.paused) this.element.pause();
    }
    close() {
        this.pause();
        this.element.removeAttribute('src');
        this.element.load();
    }
}

// Runs inside the AudioWorklet. It is sent there as source text, so it can use nothing
// from this module. A second instance of the game's module provides the mixer.
function relayMixer() {
    class Mixer extends AudioWorkletProcessor {
        constructor() {
            super();
            this.state = 0;
            // Memory for loaded clips: blocks in use per release epoch, and spare ones.
            this.epochs = new Map();
            this.spare = [];
            this.port.onmessage = ({data}) => {
                try {
                    this.receive(data);
                } catch (error) {
                    this.port.postMessage({type: 'failed', reason: String(error)});
                }
            };
            this.port.onmessageerror = () => this.port.postMessage({type: 'failed', reason: 'unreadable message'});
        }
        // The module's allocator never runs here, so new pages are free to use.
        alloc(bytes) { return this.memory.grow(Math.ceil(bytes / 65536)) * 65536; }
        copy(bytes) {
            const at = this.alloc(bytes.byteLength);
            new Uint8Array(this.memory.buffer, at).set(new Uint8Array(bytes.buffer));
            return at;
        }
        async load(code) {
            const module = await WebAssembly.compile(code), imports = {};
            // The mixer calls none of the game's imports.
            for (const {module: from, name} of WebAssembly.Module.imports(module))
                (imports[from] ??= {})[name] = () => 0;
            this.exports = (await WebAssembly.instantiate(module, imports)).exports;
            this.memory = this.exports.memory;
            this.port.postMessage({type: 'loaded'});
        }
        setClip({slot, epoch, pcm}) {
            let at;
            if (epoch < 0) {
                at = this.copy(pcm);
            } else {
                let blocks = this.epochs.get(epoch);
                if (!blocks) this.epochs.set(epoch, blocks = []);
                let block = blocks[blocks.length - 1];
                if (!block || block.size - block.used < pcm.byteLength) {
                    const found = this.spare.findIndex(b => b.size >= pcm.byteLength);
                    if (found >= 0) {
                        block = this.spare.splice(found, 1)[0];
                    } else {
                        const size = Math.max(4 << 20, Math.ceil(pcm.byteLength / 65536) * 65536);
                        block = {at: this.alloc(size), size};
                    }
                    block.used = 0;
                    blocks.push(block);
                }
                at = block.at + block.used;
                block.used += pcm.byteLength;
                new Uint8Array(this.memory.buffer, at).set(new Uint8Array(pcm.buffer));
            }
            this.exports.engine_web_audio_set_clip(this.state, slot, at, pcm.length / 2);
        }
        // Once the mixer has applied a release, no voice reads what was loaded before it.
        collect() {
            const released = this.exports.engine_web_audio_unloaded(this.state);
            for (const [epoch, blocks] of this.epochs)
                if (epoch < released) {
                    this.spare.push(...blocks);
                    this.epochs.delete(epoch);
                }
        }
        receive(message) {
            if (message.type === 'load') {
                this.load(message.code).catch(error => this.port.postMessage({type: 'failed', reason: String(error)}));
            } else if (message.type === 'start') {
                const state = this.state = this.copy(message.state);
                message.clips.forEach(clip => this.setClip(clip));
                // Commands, music, status and one render quantum of PCM.
                this.commandsAt = this.alloc(message.room);
                this.musicAt = this.commandsAt + message.commandRoom;
                this.statusAt = this.alloc(65536);
                this.pcmAt = this.statusAt + 64;
                this.start = message.frame;
            } else if (message.type === 'feed') {
                const {commands, music} = message;
                message.clips.forEach(clip => this.setClip(clip));
                new Uint8Array(this.memory.buffer).set(commands, this.commandsAt);
                new Uint8Array(this.memory.buffer).set(music, this.musicAt);
                this.exports.engine_web_audio_push(this.state, this.commandsAt, commands.length / message.commandBytes,
                    this.musicAt, music.length / message.musicBytes);
            } else if (message.type === 'silent') {
                // No device is pulling, so the page paces the mixer by its own clock.
                for (let left = message.frames, ms = message.ms; left > 0; left -= 128, ms += 128000 / sampleRate)
                    this.mix(Math.min(128, left), ms * 1e6);
                this.report(message.frames, true);
            }
        }
        mix(frames, ns) {
            this.exports.engine_web_audio_mix(this.state, this.pcmAt, frames, BigInt(Math.round(ns)));
            this.collect();
        }
        report(frames, wall) {
            this.exports.engine_web_audio_status(this.state, this.statusAt);
            const status = new Uint8Array(this.memory.buffer, this.statusAt, 56).slice();
            this.port.postMessage({type: 'status', status, frames, wall, end: currentFrame + 128}, [status.buffer]);
        }
        process(_, [output]) {
            if (!this.state) return true;
            const [left, right] = output;
            // Until then, what the page already scheduled is still playing.
            const skip = Math.max(0, this.start - currentFrame), frames = left.length - skip;
            if (frames <= 0) return true;
            this.mix(frames, (currentFrame + skip) * 1e9 / sampleRate);
            const pcm = new Float32Array(this.memory.buffer, this.pcmAt, frames * 2);
            for (let i = 0; i < frames; ++i) {
                left[skip + i] = pcm[2 * i];
                right[skip + i] = pcm[2 * i + 1];
            }
            this.report(frames, false);
            return true;
        }
    }
    registerProcessor('relay-mixer', Mixer);
}

// Mixes in an AudioWorklet, so that the queue is a few milliseconds and a busy page does
// not interrupt the sound. Until the worklet is ready, and where there is none, the main
// thread mixes a little ahead of the output clock instead.
class Output {
    constructor(host, block) {
        this.host = host;
        this.block = Math.min(MAX_BLOCK, Math.max(64, block || 128));
        this.lead = LEAD;
        this.next = 0; // next frame on the AudioContext timeline
        this.wall = performance.now(); // next frame time while no device is running
        this.pumped = this.settled = this.wall;
        this.presented = 0;
        this.live = false;
        this.node = null; // set once the worklet owns the mixer
        this.report = null;
        try {
            this.context = new AudioContext({sampleRate: RATE, latencyHint: 'interactive'});
        } catch (error) {
            console.warn('Relay: audio output is unavailable, mixing silently', error);
        }
        this.timer = setInterval(() => host.guard(() => this.pump()), 10);
        if (host.settings.audioWorklet !== false) this.load().catch(error => this.unavailable(error));
    }
    unavailable(reason) {
        console.warn('Relay: no audio worklet, mixing on the main thread', reason);
        this.pending?.disconnect();
        this.pending = null;
    }
    async load() {
        const {context, host} = this;
        if (!context?.audioWorklet || !host.exports.engine_web_audio_state) return;
        if (!host.code) return this.unavailable('start() got a compiled module, pass the bytes instead');
        const source = `(${relayMixer})()`;
        const blob = URL.createObjectURL(new Blob([source], {type: 'text/javascript'}));
        try {
            // Some browsers refuse blob: modules in pages opened from disk.
            await context.audioWorklet.addModule(blob)
                .catch(() => context.audioWorklet.addModule(`data:text/javascript,${encodeURIComponent(source)}`));
        } finally {
            URL.revokeObjectURL(blob);
        }
        if (host.done) return;
        const node = new AudioWorkletNode(context, 'relay-mixer', {numberOfInputs: 0, outputChannelCount: [2]});
        this.pending = node;
        node.onprocessorerror = () => host.guard(() => {
            if (this.node) throw new Error('the audio worklet stopped');
            this.unavailable('processor error');
        });
        node.port.onmessage = ({data}) => host.guard(() => this.receive(node, data));
        node.connect(context.destination);
        node.port.postMessage({type: 'load', code: host.code});
    }
    // Hands the mixer over. From here the main thread only produces.
    adopt(node) {
        const {host} = this, wasm = host.exports;
        const state = wasm.engine_web_audio_state(host.audioState);
        this.commandRoom = COMMANDS * COMMAND_BYTES;
        this.room = this.commandRoom + MUSIC * MUSIC_BYTES;
        // Private pages for the copies. The Rust allocator accepts gaps.
        this.statusAt = host.memory.grow(Math.ceil((this.room + 64) / 65536)) * 65536;
        this.commandsAt = this.statusAt + 64;
        this.musicAt = this.commandsAt + this.commandRoom;
        wasm.engine_web_audio_clips(state, this.statusAt);
        const [fixed, freed, loaded] = new Uint32Array(host.memory.buffer, this.statusAt, 3);
        const clips = [];
        for (let slot = 0; slot < fixed; ++slot) clips.push({...this.clip(state, slot), epoch: -1});
        this.sentClips = freed;
        clips.push(...this.newClips(state, loaded));
        wasm.engine_web_audio_cursors(state, this.statusAt);
        this.sent = [...new Uint32Array(host.memory.buffer, this.statusAt, 2)];
        const copy = host.view(state, wasm.engine_web_audio_size()).slice();
        node.port.postMessage({
            type: 'start', state: copy, clips, room: this.room, commandRoom: this.commandRoom,
            frame: this.live ? this.next : 0,
        }, [copy.buffer, ...clips.map(clip => clip.pcm.buffer)]);
        this.state = state;
        this.node = node;
        this.pending = null;
        this.wall = performance.now();
        host.stats.audioWorklet = true;
    }
    clip(state, slot) {
        const {host} = this;
        host.exports.engine_web_audio_clip(state, slot, this.statusAt);
        const [at, frames, epoch] = new Uint32Array(host.memory.buffer, this.statusAt, 3);
        return {slot, epoch, pcm: new Float32Array(host.memory.buffer, at, frames * 2).slice()};
    }
    // Copies of the clips loaded since the last call.
    newClips(state, loaded) {
        const clips = [];
        for (; this.sentClips !== loaded; this.sentClips = (this.sentClips + 1) >>> 0)
            clips.push(this.clip(state, STATIC_CLIPS + this.sentClips % DYNAMIC_CLIPS));
        return clips;
    }
    receive(node, data) {
        const {host} = this;
        if (data.type === 'loaded') {
            this.adopt(node);
        } else if (data.type === 'failed') {
            if (this.node) throw new Error(`the audio worklet failed: ${data.reason}`);
            this.unavailable(data.reason);
        } else if (data.type === 'status') {
            host.stats.audioFrames += data.frames;
            const view = new DataView(data.status.buffer);
            // The mixer stamped context time, or page time when no device ran.
            const stamped = Number(view.getBigUint64(32, true)) / 1e6;
            this.presented = Math.max(this.presented, data.wall ? stamped : this.origin(performance.now()) + stamped);
            view.setBigUint64(32, ns(this.presented), true);
            this.report = {view, end: data.end, next: view.getBigUint64(40, true), wall: data.wall};
            this.accept(view);
        }
    }
    accept(view) {
        this.host.view(this.statusAt, STATUS_BYTES).set(new Uint8Array(view.buffer));
        this.host.exports.engine_web_audio_accept(this.state, this.statusAt);
        const [, , , , low] = new Uint32Array(view.buffer);
        this.host.stats.musicUnderruns = low;
    }
    // Before an update: the worklet has mixed on since its last report.
    refresh() {
        const report = this.report;
        if (!this.node || !report || report.wall || report.view.getUint32(48, true)) return;
        const since = Math.round(this.context.currentTime * RATE) - report.end;
        report.view.setBigUint64(40, report.next + BigInt(Math.min(RATE / 5, Math.max(0, since))), true);
        this.accept(report.view);
    }
    // After an update: send what it queued.
    flush() {
        const {host, node} = this;
        if (!node) return;
        const wasm = host.exports;
        wasm.engine_web_audio_clips(this.state, this.statusAt);
        const clips = this.newClips(this.state, new Uint32Array(host.memory.buffer, this.statusAt, 3)[2]);
        const commandCount = wasm.engine_web_audio_commands(this.state, this.sent[0], this.commandsAt);
        const musicCount = wasm.engine_web_audio_music(this.state, this.sent[1], this.musicAt);
        if (commandCount || musicCount || clips.length) {
            const commands = host.view(this.commandsAt, commandCount * COMMAND_BYTES).slice();
            const music = host.view(this.musicAt, musicCount * MUSIC_BYTES).slice();
            node.port.postMessage(
                {type: 'feed', clips, commands, music, commandBytes: COMMAND_BYTES, musicBytes: MUSIC_BYTES},
                [commands.buffer, music.buffer, ...clips.map(clip => clip.pcm.buffer)]);
            this.sent = [(this.sent[0] + commandCount) >>> 0, (this.sent[1] + musicCount) >>> 0];
        }
    }
    unlock() {
        if (this.context?.state !== 'running' && !this.host.suspended)
            this.context?.resume().catch(() => {});
    }
    // Map the output timeline to performance.now(), the input timeline.
    origin(now) {
        const {context} = this, stamp = context.getOutputTimestamp?.();
        return stamp?.performanceTime > 0 && stamp.contextTime > 0 && Math.abs(now - stamp.performanceTime) < 1000
            ? stamp.performanceTime - stamp.contextTime * 1000
            : now + ((context.outputLatency || context.baseLatency || 0) - context.currentTime) * 1000;
    }
    mix(frames, ms) {
        const {host} = this;
        // The game sees a monotonic playback clock, also across device changes.
        this.presented = Math.max(this.presented, ms);
        host.mix(host.audioState, host.pcm, frames, ns(this.presented));
        host.stats.audioFrames += frames;
        return new Float32Array(host.memory.buffer, host.pcm, frames * 2);
    }
    pump() {
        const {host, context, block, node} = this;
        if (host.suspended || host.done) return;
        const now = performance.now(), gap = now - this.pumped;
        this.pumped = now;
        if (context?.state !== 'running') {
            this.live = false;
            if (this.wall < now - 250) this.wall = now;
            const from = this.wall;
            let frames = 0;
            for (; this.wall < now + 10; this.wall += block * 1000 / RATE, frames += block)
                if (!node) this.mix(block, this.wall);
            if (node && frames) node.port.postMessage({type: 'silent', frames, ms: from});
            return;
        }
        if (node) return;
        const clock = context.currentTime;
        if (!this.live || this.next / RATE < clock + 0.003) {
            if (this.live) {
                ++host.stats.underruns;
                // A blocked page (loading, a debugger) says nothing about the lead it needs.
                if (gap < 100) this.lead = Math.min(MAX_LEAD, this.lead * 1.4);
                this.settled = now;
            }
            this.live = true;
            this.next = Math.ceil((clock + 0.008) * RATE);
        } else if (this.lead > LEAD && now - this.settled > 2000) {
            this.lead = Math.max(LEAD, this.lead * 0.8);
            this.settled = now;
        }
        const blocks = Math.ceil(((clock + this.lead) * RATE - this.next) / block);
        if (blocks <= 0) return;
        const origin = this.origin(now);
        const buffer = context.createBuffer(2, blocks * block, RATE);
        const left = buffer.getChannelData(0), right = buffer.getChannelData(1);
        for (let b = 0; b < blocks; ++b) {
            const pcm = this.mix(block, origin + (this.next + b * block) / RATE * 1000);
            for (let i = 0, o = b * block; i < block; ++i, ++o) {
                left[o] = pcm[2 * i];
                right[o] = pcm[2 * i + 1];
            }
        }
        const source = context.createBufferSource();
        source.buffer = buffer;
        source.connect(context.destination);
        source.start(this.next / RATE);
        this.next += blocks * block;
        this.wall = now;
    }
    suspend() {
        this.live = false;
        this.context?.suspend().catch(() => {});
    }
    close() {
        clearInterval(this.timer);
        this.context?.close().catch(() => {});
    }
}

class Host {
    constructor(options) {
        this.settings = options;
        this.canvas = options.canvas;
        this.stats = {frames: 0, audioFrames: 0, underruns: 0, inputDrops: 0,
            audioWorklet: false, musicUnderruns: 0};
        this.events = [];
        this.signals = new AbortController();
        this.resolution = [0, 0];
        this.cursor = 0;
        this.captured = true;
        this.held = new Map();
        this.counts = new Uint8Array(29);
        this.padHeld = new Uint8Array(29);
        this.navigation = 0;
        this.pads = Array.from({length: 4}, () => ({connected: false, buttons: 0, axes: [0, 0, 0, 0, 0, 0]}));
        this.pointers = new Map();
        this.mouseButtons = 0;
        this.mouseAt = null; // last client position, 'left' once it leaves the canvas
        this.pointerSent = null;
        this.touches = new Map(); // pointerId to contact id
        this.suspended = this.paused = this.done = this.blurred = false;
        this.memoryStore = new Map();
        this.pack = new Uint8Array(0);
        this.movies = new Map();
        this.movieId = 0;
    }

    imports() {
        const text = (at, length) => new TextDecoder().decode(this.view(at, length));
        const cstring = at => {
            const all = new Uint8Array(this.memory.buffer);
            return text(at, all.indexOf(0, at) - at);
        };
        return {env: {
            engine_host_run: (app, options) => {
                if (!this.begin(app, options)) return -1;
                // Leave main without returning. Its frame stays on the wasm stack, so the
                // borrowed game and mixer remain valid for every later callback.
                throw UNWIND;
            },
            engine_host_set_cursor: cursor => {
                if (cursor < CURSORS.length && cursor !== this.cursor) {
                    this.cursor = cursor;
                    this.canvas.style.cursor = CURSORS[cursor];
                }
            },
            engine_host_set_pointer_captured: captured => { this.captured = captured !== 0; },
            engine_host_set_render_resolution: (width, height) => {
                if (RESOLUTIONS.includes(`${width}x${height}`)) this.resolution = [width, height];
            },
            engine_ticks_ns: () => ns(performance.now()),
            engine_random_seed: () => crypto.getRandomValues(new BigUint64Array(1))[0],
            engine_log: (at, length) => {
                this.panic = text(at, length);
                console.error(this.panic);
            },
            engine_store_read: (name, bank, out, capacity) => {
                try {
                    const key = `relay/${cstring(name)}/${bank}`;
                    const saved = this.memoryStore.get(key) ?? this.storage().getItem(key);
                    if (saved == null) return 0;
                    const raw = atob(saved);
                    if (capacity >= raw.length) {
                        const to = this.view(out, raw.length);
                        for (let i = 0; i < raw.length; ++i) to[i] = raw.charCodeAt(i);
                    }
                    return raw.length;
                } catch (error) {
                    // Some browsers deny storage to local files and private windows.
                    if (error.name === 'SecurityError') return 0;
                    console.error('Relay storage:', error);
                    return -1;
                }
            },
            engine_store_write: (name, bank, data, count) => {
                let raw = '';
                const from = this.view(data, count);
                for (let i = 0; i < count; i += 8192) raw += String.fromCharCode(...from.subarray(i, i + 8192));
                const key = `relay/${cstring(name)}/${bank}`;
                try {
                    this.storage().setItem(key, btoa(raw));
                    return 0;
                } catch (error) {
                    if (error.name !== 'SecurityError') {
                        console.error('Relay storage:', error);
                        return -1;
                    }
                    if (!this.memoryStore.size) console.warn('Relay: this page cannot save, progress lasts until it closes');
                    this.memoryStore.set(key, btoa(raw));
                    return 0;
                }
            },
            engine_video_open: (path, width, height) => {
                const name = cstring(path);
                const url = this.settings.video ? this.settings.video(name) : name;
                if (!url) return 0;
                this.movies.set(++this.movieId, new Movie(url, width, height));
                return this.movieId;
            },
            engine_video_duration_ns: id => BigInt(Math.round((this.movies.get(id)?.duration ?? 0) * 1e9)),
            engine_video_frame: (id, time, out) => {
                const movie = this.movies.get(id);
                if (!movie) return -1;
                return movie.frame(Number(time) / 1e9, () => this.view(out, movie.width * movie.height * 4));
            },
            engine_video_stats: (id, out) => {
                // EngineVideoStats: decoder (2 = OS), decode_us, decoded, skipped.
                new Uint32Array(this.memory.buffer, out, 4).set([2, 0, this.movies.get(id)?.decoded ?? 0, 0]);
            },
            engine_video_close: id => {
                this.movies.get(id)?.close();
                this.movies.delete(id);
            },
            engine_asset_size: () => this.pack.length,
            engine_asset_read: (offset, out, count) => {
                if (offset + count > this.pack.length) return -1;
                this.view(out, count).set(this.pack.subarray(offset, offset + count));
                return 0;
            },
        }};
    }

    storage() { return this.settings.storage ?? localStorage; }
    view(at, length) { return new Uint8Array(this.memory.buffer, at, length); }

    launch(instance) {
        this.exports = instance.exports;
        this.memory = this.exports.memory;
        this.exports.engine_web_init?.();
        this.renderer = this.createRenderer();
        // The game keeps draw commands instead of pixels when they can be drawn.
        this.exports.engine_web_gpu_quads?.(this.renderer.quads ? 1 : 0);
        // Private pages for host-owned buffers. The Rust allocator accepts gaps.
        this.eventsAt = this.memory.grow(1) * 65536;
        this.frameAt = this.eventsAt + MAX_INPUTS * EVENT_BYTES;
        this.pcm = this.frameAt + 512;
        try {
            const code = this.exports.main(0, 0);
            throw new Error(`the game ended before opening its host (exit code ${code})`);
        } catch (error) {
            if (error !== UNWIND) throw this.explain(error);
        }
    }

    createRenderer() {
        try {
            return new Renderer(this.canvas, this.settings.gpuQuads !== false);
        } catch (error) {
            console.warn('Relay: WebGL2 failed, drawing on a 2D canvas', error);
            return new Canvas2DRenderer(this.canvas);
        }
    }

    explain(error) {
        return this.panic ? new Error(this.panic, {cause: error}) : error;
    }
    // Every entry from the browser goes through here, so a trap stops the game once.
    guard(work) {
        if (this.done) return;
        try {
            work();
        } catch (error) {
            this.finish(this.explain(error));
        }
    }

    begin(app, at) {
        const data = new DataView(this.memory.buffer);
        const u32 = (base, offset) => data.getUint32(base + offset, true);
        if (this.update || u32(app, 0) !== ABI || u32(app, 4) !== 24) return false;
        const table = this.exports.__indirect_function_table;
        this.gameState = u32(app, 8);
        this.audioState = u32(app, 12);
        this.update = table.get(u32(app, 16));
        this.mix = table.get(u32(app, 20));
        this.base = [u32(at, 0), u32(at, 4)];
        this.maxFrames = u32(at, 8);
        this.view3d = {debugView: u32(at, 40), exposure: data.getFloat32(at + 48, true)};
        this.ui = u32(at, 68) !== 0;
        this.keypad = u32(at, 72);
        this.lookEnabled = this.ui && (this.keypad & LOOK) !== 0;
        this.keymap = this.keypad & KEYS ? keypadKeys(/Mac|iP/.test(navigator.platform)) : LANE_KEYS;
        this.output = new Output(this, u32(at, 12));
        this.listen();
        this.measure();
        this.output.unlock();
        this.setSuspended();
        this.schedule();
        return true;
    }

    schedule() {
        if (!this.done && !this.request)
            this.request = requestAnimationFrame(() => {
                this.request = 0;
                this.guard(() => this.tick());
            });
    }

    // ---- input queue ----
    push(action, value, ms = performance.now()) {
        const list = this.events, last = list[list.length - 1];
        value >>>= 0;
        if (last?.action === action && last.ms <= ms) {
            if (action === UI.RESIZE || action === PHYSICAL.POINTER ||
                (action & 0xffff0000) === PHYSICAL.TOUCH_MOVE || (action & 0xff0000ff) === UI.MOVE) {
                last.ms = ms;
                last.value = value;
                return true;
            }
            if (action === UI.LOOK || action === PHYSICAL.WHEEL) {
                const add = shift => clampInt16((last.value << (16 - shift) >> 16) + (value << (16 - shift) >> 16));
                last.value = pack(add(0), add(16));
                last.ms = ms;
                return true;
            }
        }
        const kind = action & 0xffff0000;
        const base = action & 0xff0000ff;
        const critical = (kind >= PHYSICAL.KEY && kind <= PHYSICAL.AXIS && !value) || kind === PHYSICAL.DISCONNECTED ||
            action === PHYSICAL.RESET || kind === PHYSICAL.TOUCH_UP || kind === PHYSICAL.TOUCH_CANCEL || [A.QUIT, A.SUSPEND, A.RESUME].includes(action) ||
            base === UI.UP || base === UI.CANCEL || (action <= A.TURN_RIGHT && !value);
        if (!critical && list.length >= MAX_INPUTS - 16) {
            ++this.stats.inputDrops;
            return false;
        }
        if (list.length === MAX_INPUTS) {
            list.shift();
            ++this.stats.inputDrops;
        }
        let i = list.length;
        while (i && list[i - 1].ms > ms) --i;
        list.splice(i, 0, {action, value, ms});
        return true;
    }
    time(event) {
        const now = performance.now();
        return event.timeStamp > now - 1000 && event.timeStamp <= now ? event.timeStamp : now;
    }

    // Keyboard and pads share an action, so only the combined edge is sent.
    hold(action, down, ms) {
        const before = this.counts[action] + this.padHeld[action] > 0;
        this.counts[action] += down ? 1 : -1;
        const after = this.counts[action] + this.padHeld[action] > 0;
        if (before !== after) this.push(action, after ? 1 : 0, ms);
    }
    releaseKeys(ms = performance.now()) {
        for (const [code, entry] of this.held) {
            if (entry.action >= 0) this.hold(entry.action, false, ms);
            if (this.keypad & RAW && HID[code]) this.push(PHYSICAL.KEY | HID[code], 0, ms);
        }
        this.held.clear();
    }
    key(event, down) {
        if (this.suspended) return;
        const {code} = event, ms = this.time(event);
        const raw = this.keypad & RAW ? HID[code] : 0;
        const mapped = this.keymap[code];
        const arrow = this.ui ? ARROWS[code] : undefined;
        if (down) {
            const shortcut = event.metaKey || event.altKey || (event.ctrlKey && !(this.keypad & (KEYS | RAW)));
            if (shortcut && !this.held.has(code) && !(raw >= 224)) return;
            // Keep function keys such as reload and fullscreen with the browser.
            if ((raw || mapped !== undefined || arrow) && !/^F\d+$/.test(code)) event.preventDefault();
            if (event.repeat || this.held.has(code)) return;
            if (code === 'Escape') {
                this.escapeAt = ms;
                if (this.fakeEscape && ms - this.fakeEscape < 250) return;
            }
            const action = raw || arrow || mapped === undefined ? -1 : mapped;
            this.held.set(code, {action});
            if (raw) this.push(PHYSICAL.KEY | raw, 1, ms);
            if (arrow) this.push(arrow, 1, ms);
            if (action >= 0) this.hold(action, true, ms);
        } else {
            // macOS browsers omit key releases while Command is down.
            if (code.startsWith('Meta')) return this.releaseKeys(ms);
            const entry = this.held.get(code);
            if (!entry) return;
            event.preventDefault();
            this.held.delete(code);
            if (raw) this.push(PHYSICAL.KEY | raw, 0, ms);
            if (entry.action >= 0) this.hold(entry.action, false, ms);
        }
    }

    // The browser consumes Escape to release the pointer. Pass it on like the desktop hosts.
    lockChanged() {
        const locked = document.pointerLockElement === this.canvas;
        if (locked === this.looking) return;
        this.looking = locked;
        if (locked) {
            this.cancelPointers();
            return;
        }
        const wanted = this.lookEnabled && this.captured && !this.suspended;
        if (!wanted || !document.hasFocus() || document.hidden) return;
        const now = performance.now();
        if (this.escapeAt && now - this.escapeAt < 250) return;
        this.fakeEscape = now;
        if (this.keypad & RAW) {
            this.push(PHYSICAL.KEY | HID.Escape, 1, now);
            this.push(PHYSICAL.KEY | HID.Escape, 0, now);
        } else {
            this.hold(A.BACK, true, now);
            this.hold(A.BACK, false, now);
        }
    }
    syncLock() {
        const wanted = this.lookEnabled && this.captured && !this.suspended;
        if (!wanted && this.looking) document.exitPointerLock();
        // Pointer lock needs a recent click or key press and is refused briefly after Escape.
        if (wanted && !this.looking && !this.locking && navigator.userActivation?.isActive !== false &&
            performance.now() - (this.lockTried ?? -1e9) > 300) this.lock();
    }
    lock() {
        this.locking = true;
        this.lockTried = performance.now();
        Promise.resolve(this.canvas.requestPointerLock?.()).catch(() => {}).finally(() => { this.locking = false; });
    }

    cancelPointers() {
        const ms = performance.now();
        for (const id of this.pointers.values()) this.push(UI.CANCEL | (id << 8), 0, ms);
        this.pointers.clear();
    }
    pointer(event, phase) {
        const ms = this.time(event);
        const mouse = event.pointerType === 'mouse';
        if (phase === UI.DOWN) {
            this.canvas.focus({preventScroll: true});
            this.output.unlock();
            if (this.blurred) {
                this.blurred = false;
                this.setSuspended();
            }
        }
        if (this.suspended) return;
        if (!mouse && this.keypad & RAW) this.touch(event, ms);
        if (mouse && this.keypad & RAW) {
            const left = event.type === 'pointerleave' || event.type === 'pointercancel';
            this.mouseAt = left ? 'left' : {x: event.clientX, y: event.clientY};
            // The click's own position precedes its button.
            this.trackPointer(ms);
            // A released pointer keeps reporting a drag that ends outside the canvas.
            if (phase === UI.DOWN && !this.captured) this.canvas.setPointerCapture(event.pointerId);
            const changed = this.mouseButtons ^ event.buttons;
            for (let b = 0; b < 3; ++b)
                if (changed & (1 << b)) this.push(PHYSICAL.MOUSE | b, event.buttons >> b & 1, ms);
            this.mouseButtons = event.buttons;
        }
        if (this.lookEnabled && this.captured && !this.looking && phase === UI.DOWN && mouse) this.syncLock();
        if (!this.ui) return;
        if (this.looking) {
            if (phase === UI.MOVE && (event.movementX || event.movementY))
                this.push(UI.LOOK, pack(clampInt16(event.movementX), clampInt16(event.movementY)), ms);
            return;
        }
        // Pointer id 0 is the mouse. Touch and pen contacts take the lowest free id.
        let id = this.pointers.get(event.pointerId);
        if (id === undefined) {
            if (phase === UI.UP || phase === UI.CANCEL || (!mouse && phase === UI.MOVE)) return;
            id = 0;
            if (!mouse) while ([...this.pointers.values(), 0].includes(id)) ++id;
        }
        const [px, py, inside] = this.picturePoint(event.clientX, event.clientY);
        const pressed = phase === UI.DOWN || (event.buttons & 1) !== 0;
        if (!inside && !pressed && phase !== UI.CANCEL) phase = UI.CANCEL;
        if (phase === UI.CANCEL && !this.pointers.has(event.pointerId)) return;
        if (mouse && (phase === UI.DOWN || phase === UI.UP) && event.button !== 0) return;
        if (phase === UI.DOWN) this.canvas.setPointerCapture(event.pointerId);
        this.pointers.set(event.pointerId, id);
        const axis = v => Math.max(0, Math.min(65535, Math.floor(v * 65535)));
        this.push(phase | (id << 8), phase === UI.CANCEL ? 0 : pack(axis(px), axis(py)), ms);
        if (phase === UI.CANCEL || (phase === UI.UP && !mouse)) this.pointers.delete(event.pointerId);
    }

    // Where a client position falls in the picture, 0..1 inside it.
    picturePoint(clientX, clientY) {
        const box = this.canvas.getBoundingClientRect();
        const [x, y, w, h] = this.viewport;
        const px = ((clientX - box.left) / box.width * this.canvas.width - x) / w;
        const py = ((clientY - box.top) / box.height * this.canvas.height - y) / h;
        return [px, py, px >= 0 && py >= 0 && px < 1 && py < 1];
    }
    // The absolute cursor, for a physical-input game that released pointer capture.
    trackPointer(ms = performance.now()) {
        if (!(this.keypad & RAW)) return;
        if (this.captured || this.suspended || this.looking) {
            this.pointerSent = null; // report again on the next release
            return;
        }
        if (!this.mouseAt || !this.viewport) return;
        let next = 'left';
        if (this.mouseAt !== 'left') {
            const [px, py, inside] = this.picturePoint(this.mouseAt.x, this.mouseAt.y);
            if (inside) next = packPoint(px, py);
        }
        if (next === this.pointerSent) return;
        const sent = next === 'left' ? this.push(PHYSICAL.POINTER_LEFT, 0, ms)
            : this.push(PHYSICAL.POINTER, next, ms);
        if (sent) this.pointerSent = next;
    }

    // A finger or pen, for a physical-input game.
    touch(event, ms) {
        if (!this.viewport) return;
        const [px, py, inside] = this.picturePoint(event.clientX, event.clientY);
        let id = this.touches.get(event.pointerId), kind;
        if (event.type === 'pointerdown') {
            if (!inside || id !== undefined) return;
            const used = [...this.touches.values()];
            for (id = 0; used.includes(id);) ++id;
            kind = PHYSICAL.TOUCH_DOWN;
        } else if (id === undefined) return;
        else if (event.type === 'pointermove') kind = PHYSICAL.TOUCH_MOVE;
        else if (event.type === 'pointerup') kind = PHYSICAL.TOUCH_UP;
        else kind = PHYSICAL.TOUCH_CANCEL; // pointercancel, or a leave without an up
        if (!this.push(kind | id, packPoint(px, py), ms)) return;
        if (kind === PHYSICAL.TOUCH_DOWN) {
            this.canvas.setPointerCapture(event.pointerId);
            this.touches.set(event.pointerId, id);
        } else if (kind !== PHYSICAL.TOUCH_MOVE) this.touches.delete(event.pointerId);
    }

    // 120 units a notch, positive right and down.
    wheel(event) {
        if (!(this.keypad & RAW) || this.captured || this.suspended || this.looking) return;
        const ms = this.time(event);
        this.mouseAt = {x: event.clientX, y: event.clientY};
        this.trackPointer(ms);
        if (typeof this.pointerSent !== 'number') return; // outside the picture
        event.preventDefault(); // the game scrolls, not the page
        // wheelDelta is 120 a notch in Chrome and Safari. Elsewhere 100 px or 3 lines make one.
        const scale = [1.2, 40, 360][event.deltaMode];
        const units = (legacy, delta) => clampInt16(legacy ? -legacy : delta * scale);
        const x = units(event.wheelDeltaX, event.deltaX), y = units(event.wheelDeltaY, event.deltaY);
        if (x || y) this.push(PHYSICAL.WHEEL, pack(x, y), ms);
    }

    pollPads() {
        const pads = navigator.getGamepads?.() ?? [];
        const now = performance.now();
        const next = new Uint8Array(29);
        let navigation = 0;
        for (let index = 0; index < 4; ++index) {
            const pad = pads[index]?.connected && pads[index].mapping === 'standard' ? pads[index] : null;
            const down = i => pad.buttons[i]?.pressed;
            if (this.keypad & RAW) this.pollPhysicalPad(this.pads[index], (index + 2) << 8, pad, now);
            if (!pad) continue;
            if (this.ui) {
                if (!(this.keypad & RAW) && down(1)) next[A.BACK] = 1;
                const [x = 0, y = 0] = pad.axes;
                if (down(14) || x < -0.49) navigation |= 1;
                if (down(15) || x > 0.49) navigation |= 2;
                if (down(12) || y < -0.49) navigation |= 4;
                if (down(13) || y > 0.49) navigation |= 8;
                if (down(0)) navigation |= 16;
            } else if (!(this.keypad & RAW)) {
                [[2, A.LANE_0], [0, A.LANE_0 + 1], [1, A.LANE_0 + 2], [3, A.LANE_0 + 3], [9, A.CONFIRM],
                 [8, A.BACK], [4, A.PAUSE], [5, A.TOGGLE_STAGE], [6, A.TOGGLE_WALL]]
                    .forEach(([button, action]) => { if (down(button)) next[action] = 1; });
            }
        }
        for (let action = 0; action < 29; ++action) {
            if (next[action] === this.padHeld[action]) continue;
            this.padHeld[action] = next[action];
            if (!this.counts[action]) this.push(action, next[action], now);
        }
        [UI.LEFT, UI.RIGHT, UI.UPWARD, UI.DOWNWARD, UI.ACTIVATE].forEach((action, i) => {
            if (navigation & ~this.navigation & (1 << i)) this.push(action, 1, now);
        });
        this.navigation = navigation;
    }
    pollPhysicalPad(state, id, pad, now) {
        if (!pad) {
            if (state.connected && this.push(PHYSICAL.DISCONNECTED | id, 0, now))
                Object.assign(state, {connected: false, buttons: 0, axes: [0, 0, 0, 0, 0, 0]});
            return;
        }
        if (!state.connected) {
            if (!this.push(PHYSICAL.CONNECTED | id, 1, now)) return;
            state.connected = true;
        }
        PAD_BUTTONS.forEach((button, i) => {
            const down = pad.buttons[button]?.pressed ? 1 : 0;
            if (down !== (state.buttons >> i & 1) && this.push(PHYSICAL.BUTTON | id | i, down, now))
                state.buttons ^= 1 << i;
        });
        const [lx = 0, ly = 0, rx = 0, ry = 0] = pad.axes;
        [lx, -ly, rx, -ry, pad.buttons[6]?.value ?? 0, pad.buttons[7]?.value ?? 0].forEach((v, i) => {
            const value = clampInt16(v * 32767);
            if (value !== state.axes[i] && this.push(PHYSICAL.AXIS | id | i, value & 0xffff, now))
                state.axes[i] = value;
        });
    }

    listen() {
        const {signal} = this.signals, {canvas} = this;
        const on = (target, type, work, options) =>
            target.addEventListener(type, event => this.guard(() => work(event)), {signal, ...options});
        if (!canvas.hasAttribute('tabindex')) canvas.tabIndex = 0;
        canvas.style.touchAction = 'none';
        canvas.style.outline = 'none';
        on(canvas, 'keydown', e => { this.output.unlock(); this.key(e, true); });
        on(canvas, 'keyup', e => this.key(e, false));
        on(canvas, 'blur', () => {
            this.releaseKeys();
            if (this.keypad & RAW) this.push(PHYSICAL.RESET, 0);
            this.touches.clear();
        });
        for (const [type, phase] of [['pointermove', UI.MOVE], ['pointerdown', UI.DOWN], ['pointerup', UI.UP],
                                     ['pointercancel', UI.CANCEL], ['pointerleave', UI.CANCEL]])
            on(canvas, type, e => {
                if (type !== 'pointerleave' || !(e.buttons & 1)) this.pointer(e, phase);
            });
        on(canvas, 'wheel', e => this.wheel(e), {passive: false});
        // A middle click would otherwise start the browser's autoscroll.
        on(canvas, 'mousedown', e => { if (e.button === 1 && this.keypad & RAW) e.preventDefault(); });
        // Browsers start audio on the end of a touch.
        on(canvas, 'touchend', () => this.output.unlock(), {passive: true});
        on(canvas, 'contextmenu', e => e.preventDefault());
        on(document, 'pointerlockchange', () => this.lockChanged());
        on(document, 'visibilitychange', () => this.setSuspended());
        on(window, 'blur', () => {
            this.blurred = true;
            this.setSuspended();
        });
        on(window, 'focus', () => {
            this.blurred = false;
            this.setSuspended();
        });
        on(canvas, 'webglcontextlost', e => e.preventDefault());
        on(canvas, 'webglcontextrestored', () => { this.renderer = this.createRenderer(); });
        this.observer = new ResizeObserver(() => this.guard(() => this.measure()));
        this.observer.observe(canvas);
    }

    setSuspended() {
        const suspended = document.hidden || this.blurred || this.paused;
        if (suspended === this.suspended) return;
        if (suspended) {
            this.releaseKeys();
            this.cancelPointers();
            this.padHeld.forEach((held, action) => { if (held) this.push(action, 0); });
            this.padHeld.fill(0);
            this.navigation = this.mouseButtons = 0;
            this.pointerSent = null;
            this.touches.clear();
            if (this.keypad & RAW) this.push(PHYSICAL.RESET, 0);
            this.pads.forEach(p => Object.assign(p, {connected: false, buttons: 0, axes: [0, 0, 0, 0, 0, 0]}));
        }
        this.suspended = suspended;
        this.push(suspended ? A.SUSPEND : A.RESUME, 1);
        if (suspended) {
            this.output.suspend();
            this.movies.forEach(movie => movie.pause());
            this.syncLock();
            // Hidden pages receive no animation frames.
            this.step(false);
        } else {
            this.output.unlock();
            this.schedule();
        }
    }

    measure() {
        // The drawing buffer follows the element's CSS size, up to 2560×1440 physical pixels.
        const {canvas} = this, density = devicePixelRatio || 1;
        let width = canvas.clientWidth * density, height = canvas.clientHeight * density;
        if (!width || !height) return;
        const scale = Math.min(1, 2560 / width, 1440 / height);
        width = Math.max(1, Math.round(width * scale));
        height = Math.max(1, Math.round(height * scale));
        if (canvas.width !== width) canvas.width = width;
        if (canvas.height !== height) canvas.height = height;
    }
    // Games without UI events have a fixed layout, so letterbox them.
    arrange() {
        const {width, height} = this.canvas;
        const fixed = this.resolution[0] ? this.resolution : this.ui ? null : this.base;
        const box = fixed ? fit(width, height, ...fixed) : [0, 0, width, height];
        this.viewport = box;
        this.size = this.resolution[0] ? this.resolution : box.slice(2);
        const extent = pack(Math.min(2560, this.size[0]), Math.min(1440, this.size[1]));
        if (this.ui && extent !== this.extent && this.push(UI.RESIZE, extent)) this.extent = extent;
    }

    step(present) {
        const data = new DataView(this.memory.buffer);
        const events = this.events.splice(0), now = performance.now();
        events.forEach(({ms, action, value}, i) => {
            const at = this.eventsAt + i * EVENT_BYTES;
            data.setBigUint64(at, ns(Math.min(ms, now)), true);
            data.setUint32(at + 8, action, true);
            data.setUint32(at + 12, value, true);
        });
        this.view(this.frameAt, FRAME_BYTES).fill(0);
        this.output?.refresh();
        const result = this.update(this.gameState, ns(now), this.eventsAt, events.length, present ? 1 : 0, this.frameAt);
        this.output?.flush();
        if (result < 0) throw new Error(`the game stopped with host error ${result}`);
        if (!result) this.finish();
        return result > 0;
    }

    tick() {
        if (this.suspended) return;
        if (devicePixelRatio !== this.density) {
            this.density = devicePixelRatio;
            this.measure();
        }
        this.arrange();
        // Covers a resize or capture release under a still mouse.
        this.trackPointer();
        this.pollPads();
        this.output.pump();
        if (!this.step(true)) return;
        // A video the game stopped asking about stops playing.
        for (const movie of this.movies.values()) {
            if (!movie.asked && performance.now() - movie.moved > 150) movie.pause();
            movie.asked = false;
        }
        this.syncLock();
        this.renderer.draw(this.frame(), this.size, this.viewport, this.view3d);
        this.output.pump();
        ++this.stats.frames;
        if (this.maxFrames && this.stats.frames >= this.maxFrames) this.finish();
        else this.schedule();
    }

    // Views borrow wasm memory until the next update, as the C ABI specifies.
    frame() {
        const {buffer} = this.memory, at = this.frameAt, scene = at + 12;
        const data = new DataView(buffer);
        const u32 = offset => data.getUint32(at + offset, true);
        const floats = (offset, count) => new Float32Array(buffer, scene + offset, count);
        const rgba = (offset, w, h) => u32(offset) ? new Uint8Array(buffer, u32(offset), w * h * 4) : null;
        const count = u32(16), width = u32(4), height = u32(8), sw = u32(304), sh = u32(308);
        return {
            overlay: u32(0) ? {pixels: rgba(0, width, height), width, height} : null,
            quads: u32(392) ? {
                memory: new Uint8Array(buffer), words: new Int32Array(buffer, u32(392), u32(396) * QUAD_WORDS),
                count: u32(396), width, height,
            } : null,
            scene: {
                vertexCount: count,
                vertices: count ? new Uint8Array(buffer, u32(12), count * VERTEX_BYTES) : null,
                shadowSize: u32(20),
                viewProjection: floats(12, 16), lightViewProjection: floats(76, 16),
                eyeAmbient: floats(140, 4), directionIntensity: floats(156, 4), lightColor: floats(172, 3),
                antiAliasing: floats(184, 1)[0], clear: [...floats(188, 3)], points: floats(204, 16),
            },
            surface: u32(296) ? {
                color: rgba(296, sw, sh), normal: rgba(300, sw, sh), aux: rgba(320, sw, sh),
                width: sw, height: sh, key: data.getBigUint64(at + 312, true),
            } : null,
            environment: u32(324) ? {
                pixels: new Uint16Array(buffer, u32(324), u32(328) * u32(332) * 8),
                width: u32(328), height: u32(332), key: data.getBigUint64(at + 336, true),
                intensity: data.getFloat32(at + 344, true), yaw: data.getFloat32(at + 348, true),
            } : null,
        };
    }

    finish(error) {
        if (this.done) return;
        this.done = true;
        this.signals.abort();
        this.observer?.disconnect();
        cancelAnimationFrame(this.request);
        this.output?.close();
        this.movies.forEach(movie => movie.close());
        this.movies.clear();
        if (document.pointerLockElement === this.canvas) document.exitPointerLock();
        this.canvas.style.cursor = '';
        this.renderer?.dispose();
        if (error) {
            if (this.settings.onError) this.settings.onError(error);
            else console.error(error);
        }
        this.settings.onExit?.(error ?? null);
    }
}

/** Run a Relay game in a canvas. See relay.d.ts for the options. */
export async function start(options) {
    if (!(options?.canvas instanceof HTMLCanvasElement)) throw new TypeError('start() needs a canvas element');
    const host = new Host(options);
    const [{module, code}, pack] = await Promise.all([compile(options.wasm), bytes(options.pack)]);
    host.pack = pack;
    host.code = code; // the audio worklet compiles it again
    try {
        // Games may bring their own import modules, e.g. to stream assets.
        const extra = options.imports?.(() => host.memory) ?? {};
        host.launch(await WebAssembly.instantiate(module, {...extra, ...host.imports()}));
    } catch (error) {
        host.settings = {};
        if (host.update) host.finish();
        throw error;
    }
    options.canvas.focus({preventScroll: true});
    return {
        canvas: options.canvas,
        get running() { return !host.done; },
        get stats() { return {...host.stats}; },
        pause() { host.guard(() => { host.paused = true; host.setSuspended(); }); },
        resume() { host.guard(() => { host.paused = false; host.setSuspended(); }); },
        stop() {
            host.guard(() => {
                host.push(A.QUIT, 1);
                if (host.step(false)) host.finish();
            });
        },
    };
}
