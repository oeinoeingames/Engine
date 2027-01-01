const std = @import("std");
const root = @import("root");
const with_spatial = if (@hasDecl(root, "enable_spatial")) root.enable_spatial else true;

// wasm32 has no 64-bit atomics without shared memory. The browser host runs the
// game and the mixer on one thread, where ordinary access is sufficient.
const single_thread = @import("builtin").target.cpu.arch == .wasm32;
inline fn load64(ptr: *const u64, comptime order: std.builtin.AtomicOrder) u64 {
    return if (single_thread) ptr.* else @atomicLoad(u64, ptr, order);
}
inline fn store64(ptr: *u64, value: u64, comptime order: std.builtin.AtomicOrder) void {
    if (single_thread) ptr.* = value else @atomicStore(u64, ptr, value, order);
}

const music_capacity: u32 = 8192;
const command_capacity: u32 = 1024;
const voice_capacity: u32 = 256;
// Clips registered before the split stay. Clips loaded later take the slots after
// them in turn, and are all released together.
const static_clips: u32 = 32;
const dynamic_clips: u32 = 8192;
// A clip id is its slot and the number of releases before it was loaded.
const slot_bits = 14;
const slot_mask: u32 = (1 << slot_bits) - 1;
const epoch_mask: u32 = std.math.maxInt(u32) >> slot_bits;
const emitter_capacity: u32 = if (with_spatial) 16 else 0;

const Bus = enum(u32) { music, effects, spatial };
const CommandKind = enum(u32) {
    schedule,
    finish_music,
    set_spatial,
    set_bus,
    set_volume,
    set_muted,
    set_paused,
    reset,
    start_music,
    unload,
};

const Command = extern struct {
    kind: CommandKind,
    clip: u32 = 0,
    bus: Bus = .music,
    value: u32 = 0,
    sample: u64 = 0,
    gain: f32 = 0,
    pan: f32 = 0,
    distance: f32 = 0,
    occlusion: f32 = 0,
};

const Stereo = struct {
    left: f32 = 0,
    right: f32 = 0,
};

const StreamFrame = struct {
    pcm: Stereo,
    sample: u64,
    generation: u32,
};

const Clip = struct {
    pcm: [*]const f32,
    frames: usize,
    epoch: u32,
};

const Voice = struct {
    active: bool,
    bus: Bus,
    clip: u32,
    start: u64,
    frame: usize,
    gain: f32,
    pan: f32,
    low_pass: Stereo,
    emitter: u32,
    // Admission order, to find the oldest.
    order: u32,
};

const BusMix = struct { gain: f32 = 1, pan: f32 = 0 };

const SpatialMix = struct {
    gain: f32 = 1,
    pan: f32 = 0,
    coefficient: f32 = 1,

    fn approach(current: *SpatialMix, target: SpatialMix) void {
        // A 5 ms time constant at 48 kHz.
        const smoothing = 0.00416;
        current.gain += (target.gain - current.gain) * smoothing;
        current.pan += (target.pan - current.pan) * smoothing;
        current.coefficient += (target.coefficient - current.coefficient) * smoothing;
    }
};

const Playback = extern struct {
    sample: u64,
    playback_ns: u64,
    next_sample: u64,
    paused: u32,
    generation: u32,
};

const State = struct {
    profile: u32,
    clips: [static_clips + dynamic_clips]Clip,
    clip_count: u32,

    commands: [command_capacity]Command,
    command_read: u32 align(64),
    command_write: u32 align(64),

    stream: [music_capacity]StreamFrame,
    stream_read: u32 align(64),
    stream_write: u32 align(64),

    // Written only by the producer. Dynamic loads, how many of those are free
    // again, and how many releases were queued.
    loaded: u32,
    freed: u32,
    unloads: u32,
    producer_sample: u64,
    producer_generation: u32,
    producer_music_started: bool,
    producer_music_finished: bool,

    // Written only by the renderer.
    voices: [voice_capacity]Voice align(64),
    voice_order: u32,
    unloaded: u32,
    buses: [3]BusMix,
    target_spatial: [emitter_capacity]SpatialMix,
    spatial: [emitter_capacity]SpatialMix,
    moving_emitters: u32,
    volume: f32,
    muted: bool,
    paused: bool,
    generation: u32,
    sample: u64,
    music_expected: bool,
    music_end: u64,

    // Atomics publish a coherent anchor without a lock on the audio thread.
    sequence: u64 align(64),
    playback: Playback,
    underruns: u64,
};

export fn engine_audio_size() usize {
    return @sizeOf(State);
}

export fn engine_audio_alignment() usize {
    return @alignOf(State);
}

// The caller supplies aligned zeroed state. The active flags and lengths guard all
// storage that is initialized on first use, including clip pointers.
export fn engine_audio_init(state: *State, profile: u32) void {
    state.profile = profile;
    state.buses = @splat(.{});
    state.target_spatial = @splat(.{});
    state.spatial = @splat(.{});
    state.volume = 1;
    state.music_end = std.math.maxInt(u64);
}

export fn engine_audio_register(state: *State, pcm: [*]const f32, frames: usize) u32 {
    const id = state.clip_count;
    if (id >= static_clips) return std.math.maxInt(u32);
    state.clips[id] = .{ .pcm = pcm, .frames = frames, .epoch = 0 };
    state.clip_count += 1;
    return id;
}

// The slot is free: the renderer has consumed the release of its last clip. The
// command that first names this one publishes the write below.
export fn engine_audio_load(state: *State, pcm: [*]const f32, frames: usize) u32 {
    if (frames == 0 or state.loaded -% state.freed >= dynamic_clips) return std.math.maxInt(u32);
    const slot = static_clips + state.loaded % dynamic_clips;
    state.clips[slot] = .{ .pcm = pcm, .frames = frames, .epoch = state.unloads };
    state.loaded +%= 1;
    return slot | (state.unloads & epoch_mask) << slot_bits;
}

export fn engine_audio_loaded(state: *const State) u32 {
    return state.loaded;
}

// The caller saw command_read pass the release and no longer needs the memory.
export fn engine_audio_release(state: *State, loaded: u32) void {
    state.freed = loaded;
}

export fn engine_audio_command_read(state: *const State) u32 {
    return @atomicLoad(u32, &state.command_read, .acquire);
}

export fn engine_audio_command_write(state: *const State) u32 {
    return @atomicLoad(u32, &state.command_write, .monotonic);
}

fn commandSlot(state: *const State) ?u32 {
    const write = @atomicLoad(u32, &state.command_write, .monotonic);
    const read = @atomicLoad(u32, &state.command_read, .acquire);
    return if (write -% read < command_capacity) write else null;
}

fn enqueue(state: *State, slot: u32, command: Command) void {
    state.commands[slot % command_capacity] = command;
    @atomicStore(u32, &state.command_write, slot +% 1, .release);
}

export fn engine_audio_command(state: *State, input: *const Command) u32 {
    var command = input.*;
    if (command.kind == .finish_music and state.producer_music_finished) return 1;
    const slot = commandSlot(state) orelse return 0;
    switch (command.kind) {
        .schedule => {
            const slot_id = command.clip & slot_mask;
            const epoch = command.clip >> slot_bits;
            if (slot_id < static_clips) {
                if (slot_id >= state.clip_count or epoch != 0) return 0;
            } else {
                if (slot_id >= state.clips.len or epoch != state.unloads & epoch_mask) return 0;
                if (state.clips[slot_id].frames == 0 or state.clips[slot_id].epoch != state.unloads) return 0;
            }
            command.clip = slot_id;
            if (command.bus == .spatial and (!with_spatial or state.profile != 1 or command.value >= emitter_capacity)) return 0;
        },
        .finish_music => {
            command.sample = state.producer_sample;
            state.producer_music_finished = true;
        },
        .set_spatial => {
            if (!with_spatial or state.profile != 1 or command.value >= emitter_capacity) return 0;
        },
        .reset => {
            command.sample = @atomicLoad(u32, &state.stream_write, .monotonic);
            state.producer_sample = command.value;
            state.producer_generation +%= 1;
            state.producer_music_started = false;
            state.producer_music_finished = false;
        },
        .unload => state.unloads +%= 1,
        else => {},
    }
    enqueue(state, slot, command);
    return 1;
}

fn normalized(value: f32) f32 {
    return if (std.math.isFinite(value)) std.math.clamp(value, -1, 1) else 0;
}

export fn engine_audio_write_music(state: *State, pcm: [*]const f32, frames: usize) usize {
    if (frames == 0 or state.producer_music_finished) return 0;

    const write = @atomicLoad(u32, &state.stream_write, .monotonic);
    const read = @atomicLoad(u32, &state.stream_read, .acquire);
    const count: u32 = @intCast(@min(frames, music_capacity - (write -% read)));
    if (count == 0) return 0;

    const first_write = !state.producer_music_started;
    const slot = if (first_write) commandSlot(state) orelse return 0 else 0;
    for (0..count) |i| {
        state.stream[(write +% @as(u32, @intCast(i))) % music_capacity] = .{
            .sample = state.producer_sample +| i,
            .generation = state.producer_generation,
            .pcm = .{
                .left = normalized(pcm[2 * i]),
                .right = normalized(pcm[2 * i + 1]),
            },
        };
    }
    state.producer_sample +|= count;
    @atomicStore(u32, &state.stream_write, write +% count, .release);
    if (first_write) {
        state.producer_music_started = true;
        enqueue(state, slot, .{ .kind = .start_music });
    }
    return count;
}

// A free voice, or else the one admitted longest ago. Voices still waiting for
// their sample are taken only when none is sounding.
fn voiceSlot(state: *State) *Voice {
    var oldest: *Voice = &state.voices[0];
    var oldest_started = false;
    var oldest_age: u32 = 0;
    for (&state.voices) |*voice| {
        if (!voice.active) return voice;
        const started = voice.start <= state.sample;
        const age = state.voice_order -% voice.order;
        if ((started and !oldest_started) or (started == oldest_started and age > oldest_age)) {
            oldest = voice;
            oldest_started = started;
            oldest_age = age;
        }
    }
    return oldest;
}

fn consumeCommands(state: *State, music_read: *u32) void {
    var read = @atomicLoad(u32, &state.command_read, .monotonic);
    const write = @atomicLoad(u32, &state.command_write, .acquire);
    while (read != write) : (read +%= 1) {
        const command = state.commands[read % command_capacity];
        switch (command.kind) {
            .schedule => {
                state.voice_order +%= 1;
                voiceSlot(state).* = .{
                    .active = true,
                    .bus = command.bus,
                    .clip = command.clip,
                    .start = command.sample,
                    .frame = 0,
                    .gain = command.gain,
                    .pan = command.pan,
                    .low_pass = .{},
                    .emitter = command.value,
                    .order = state.voice_order,
                };
            },
            .unload => {
                for (&state.voices) |*voice| {
                    if (voice.clip >= static_clips) voice.active = false;
                }
                state.unloaded +%= 1;
            },
            .start_music => state.music_expected = true,
            .finish_music => state.music_end = command.sample,
            .set_spatial => {
                if (!with_spatial) continue;
                state.moving_emitters |= @as(u32, 1) << @intCast(command.value);
                state.target_spatial[command.value] = .{
                    .gain = (1 - 0.8 * command.occlusion) / (1 + command.distance),
                    .pan = command.pan,
                    .coefficient = 1 - 0.975 * command.occlusion,
                };
            },
            .set_bus => {
                state.buses[@backingInt(command.bus)] = .{ .gain = command.gain, .pan = command.pan };
            },
            .set_volume => state.volume = command.gain,
            .set_muted => state.muted = command.value != 0,
            .set_paused => state.paused = command.value != 0,
            .reset => {
                for (&state.voices) |*voice| voice.active = false;
                music_read.* = @intCast(command.sample);
                state.music_expected = false;
                state.music_end = std.math.maxInt(u64);
                state.generation +%= 1;
                state.sample = command.value;
                state.spatial = state.target_spatial;
                state.moving_emitters = 0;
            },
        }
    }
    @atomicStore(u32, &state.command_read, read, .release);
}

fn publish(state: *State, playback_ns: u64, next_sample: u64) void {
    const sequence = load64(&state.sequence, .monotonic);
    store64(&state.sequence, sequence +% 1, .seq_cst);
    store64(&state.playback.sample, state.sample, .seq_cst);
    store64(&state.playback.playback_ns, playback_ns, .seq_cst);
    store64(&state.playback.next_sample, next_sample, .seq_cst);
    @atomicStore(u32, &state.playback.paused, @intFromBool(state.paused), .seq_cst);
    @atomicStore(u32, &state.playback.generation, state.generation, .seq_cst);
    store64(&state.sequence, sequence +% 2, .seq_cst);
}

export fn engine_audio_playback(state: *const State, out: *Playback) u32 {
    for (0..4) |_| {
        const first = load64(&state.sequence, .seq_cst);
        if (first == 0) return 0;
        if (first & 1 != 0) continue;
        const snapshot: Playback = .{
            .sample = load64(&state.playback.sample, .seq_cst),
            .playback_ns = load64(&state.playback.playback_ns, .seq_cst),
            .next_sample = load64(&state.playback.next_sample, .seq_cst),
            .paused = @atomicLoad(u32, &state.playback.paused, .seq_cst),
            .generation = @atomicLoad(u32, &state.playback.generation, .seq_cst),
        };
        if (first == load64(&state.sequence, .seq_cst)) {
            out.* = snapshot;
            return 1;
        }
    }
    return 0;
}

export fn engine_audio_underruns(state: *const State) u64 {
    return load64(&state.underruns, .monotonic);
}

// The browser mixes in an AudioWorklet, which has its own memory. The game keeps
// producing into its State and the host copies what is new into a second State in
// the worklet, then copies the consumer cursors and the clock anchor back.
const LinkStatus = extern struct {
    command_read: u32,
    stream_read: u32,
    unused: [2]u32 = .{ 0, 0 },
    underruns: u64,
    playback: Playback,
};

comptime {
    // platform/web/host.js copies these by size and reads LinkStatus by offset.
    if (@import("builtin").target.cpu.arch == .wasm32) {
        std.debug.assert(@sizeOf(Command) == 40 and @sizeOf(StreamFrame) == 24);
        std.debug.assert(@sizeOf(LinkStatus) == 56 and @offsetOf(LinkStatus, "playback") == 24);
    }
}

export fn engine_audio_link_cursors(state: *const State, out: *[2]u32) void {
    out.* = .{ state.command_write, state.stream_write };
}

export fn engine_audio_link_commands(state: *const State, from: u32, out: [*]Command) u32 {
    const count = @min(state.command_write -% from, command_capacity);
    for (0..count) |i| out[i] = state.commands[(from +% @as(u32, @intCast(i))) % command_capacity];
    return count;
}

export fn engine_audio_link_music(state: *const State, from: u32, out: [*]StreamFrame) u32 {
    const count = @min(state.stream_write -% from, music_capacity);
    for (0..count) |i| out[i] = state.stream[(from +% @as(u32, @intCast(i))) % music_capacity];
    return count;
}

// Music goes in with the commands, so that a callback never sees one without the other.
export fn engine_audio_link_push(
    state: *State,
    commands: [*]const Command,
    command_count: u32,
    frames: [*]const StreamFrame,
    frame_count: u32,
) void {
    for (0..frame_count) |i| {
        state.stream[state.stream_write % music_capacity] = frames[i];
        state.stream_write +%= 1;
    }
    for (0..command_count) |i| {
        state.commands[state.command_write % command_capacity] = commands[i];
        state.command_write +%= 1;
    }
}

export fn engine_audio_link_status(state: *const State, out: *LinkStatus) void {
    out.* = .{
        .command_read = state.command_read,
        .stream_read = state.stream_read,
        .underruns = state.underruns,
        .playback = state.playback,
    };
}

export fn engine_audio_link_accept(state: *State, status: *const LinkStatus) void {
    state.command_read = status.command_read;
    state.stream_read = status.stream_read;
    state.underruns = status.underruns;
    state.paused = status.playback.paused != 0;
    state.generation = status.playback.generation;
    state.sample = status.playback.sample;
    publish(state, status.playback.playback_ns, status.playback.next_sample);
}

// Static clip count, then the range of dynamic loads whose memory is still held.
export fn engine_audio_link_clips(state: *const State, out: *[3]u32) void {
    out.* = .{ state.clip_count, state.freed, state.loaded };
}

export fn engine_audio_link_clip(state: *const State, slot: u32, out: *[3]usize) void {
    const clip = state.clips[slot];
    out.* = .{ @intFromPtr(clip.pcm), clip.frames, clip.epoch };
}

// Points a copied State at this memory's own copy of a clip.
export fn engine_audio_link_set_clip(state: *State, slot: u32, pcm: [*]const f32, frames: usize) void {
    state.clips[slot] = .{ .pcm = pcm, .frames = frames, .epoch = 0 };
}

// Releases the renderer has applied. Memory of clips loaded before them is free.
export fn engine_audio_link_unloaded(state: *const State) u32 {
    return state.unloaded;
}

fn addPanned(total: *Stereo, pcm: Stereo, gain: f32, pan: f32) void {
    total.left += pcm.left * gain * (1 - @max(0, pan));
    total.right += pcm.right * gain * (1 + @min(0, pan));
}

fn lowPass(previous: f32, input: f32, coefficient: f32) f32 {
    const filtered = input * coefficient + previous * (1 - coefficient);
    // Avoid subnormals when a spatial clip trails off into silence.
    return if (@abs(filtered) < 1e-15) 0 else filtered;
}

fn readMusic(
    state: *const State,
    read: *u32,
    write: u32,
    sample: u64,
) ?Stereo {
    while (read.* != write) : (read.* +%= 1) {
        const frame = &state.stream[read.* % music_capacity];
        // A reset submitted mid-callback can be followed by writes for a new song.
        if (frame.generation != state.generation or frame.sample > sample) break;
        if (frame.sample == sample) {
            read.* +%= 1;
            return frame.pcm;
        }
    }
    return null;
}

fn render(
    comptime spatial_enabled: bool,
    state: *State,
    pcm: [*]f32,
    frames: usize,
    music_read: *u32,
) void {
    const music_write = @atomicLoad(u32, &state.stream_write, .acquire);
    const music_bus = state.buses[@backingInt(Bus.music)];
    const volume = if (state.muted) 0 else state.volume;
    var missing_music: u64 = 0;
    for (0..frames) |frame| {
        const sample = state.sample +| frame;
        var total: Stereo = .{};
        if (state.music_expected and sample < state.music_end) {
            if (readMusic(state, music_read, music_write, sample)) |music| {
                addPanned(&total, music, music_bus.gain, music_bus.pan);
            } else {
                missing_music += 1;
            }
        }

        if (spatial_enabled) {
            // One smoothing step per moving source per sample, independent
            // of how many simultaneous voices share the source.
            var pending = state.moving_emitters;
            while (pending != 0) : (pending &= pending - 1) {
                const index: u5 = @intCast(@ctz(pending));
                const target = state.target_spatial[index];
                const current = &state.spatial[index];
                current.approach(target);
                if (@abs(current.gain - target.gain) < 1e-5 and
                    @abs(current.pan - target.pan) < 1e-5 and
                    @abs(current.coefficient - target.coefficient) < 1e-5)
                {
                    current.* = target;
                    state.moving_emitters &= ~(@as(u32, 1) << index);
                }
            }
        }
        for (&state.voices) |*voice| {
            if (!voice.active or voice.start > sample) continue;

            const bus = state.buses[@backingInt(voice.bus)];
            const clip = state.clips[voice.clip];
            var source: Stereo = .{
                .left = clip.pcm[2 * voice.frame],
                .right = clip.pcm[2 * voice.frame + 1],
            };
            var gain = voice.gain * bus.gain;
            var pan = voice.pan + bus.pan;
            if (spatial_enabled and voice.bus == .spatial) {
                const spatial = state.spatial[voice.emitter];
                voice.low_pass.left = lowPass(voice.low_pass.left, source.left, spatial.coefficient);
                voice.low_pass.right = lowPass(voice.low_pass.right, source.right, spatial.coefficient);
                source = voice.low_pass;
                gain *= spatial.gain;
                pan += spatial.pan;
            }
            addPanned(&total, source, gain, std.math.clamp(pan, -1, 1));

            voice.frame += 1;
            if (voice.frame == clip.frames) voice.active = false;
        }
        pcm[2 * frame] = std.math.clamp(total.left * volume, -1, 1);
        pcm[2 * frame + 1] = std.math.clamp(total.right * volume, -1, 1);
    }
    if (missing_music != 0) {
        const previous = load64(&state.underruns, .monotonic);
        store64(&state.underruns, previous +| missing_music, .monotonic);
    }
}

export fn engine_audio_mix(state: *State, pcm: [*]f32, frames: usize, playback_ns: u64) void {
    var music_read = @atomicLoad(u32, &state.stream_read, .monotonic);
    consumeCommands(state, &music_read);
    const next_sample = if (state.paused) state.sample else state.sample +| frames;
    publish(state, playback_ns, next_sample);

    if (state.paused) {
        @memset(pcm[0 .. 2 * frames], 0);
    } else if (with_spatial and state.profile == 1) {
        render(true, state, pcm, frames, &music_read);
    } else {
        render(false, state, pcm, frames, &music_read);
    }

    state.sample = next_sample;
    @atomicStore(u32, &state.stream_read, music_read, .release);
}

test "samples from a queued reset survive the current callback" {
    var state: State = undefined;
    @memset(std.mem.asBytes(&state), 0);
    engine_audio_init(&state, 2);
    try std.testing.expectEqual(2, engine_audio_write_music(&state, &.{ 0.5, 0.5, 0.5, 0.5 }, 2));

    var music_read: u32 = 0;
    consumeCommands(&state, &music_read);
    try std.testing.expectEqual(1, engine_audio_command(&state, &.{ .kind = .reset }));
    try std.testing.expectEqual(1, engine_audio_write_music(&state, &.{ 0.25, 0.25 }, 1));

    const music_write = @atomicLoad(u32, &state.stream_write, .acquire);
    try std.testing.expectEqual(Stereo{ .left = 0.5, .right = 0.5 }, readMusic(&state, &music_read, music_write, 0).?);
    try std.testing.expectEqual(Stereo{ .left = 0.5, .right = 0.5 }, readMusic(&state, &music_read, music_write, 1).?);
    try std.testing.expect(readMusic(&state, &music_read, music_write, 2) == null);
    @atomicStore(u32, &state.stream_read, music_read, .release);

    var output: [2]f32 = undefined;
    engine_audio_mix(&state, &output, 1, 0);
    try std.testing.expectEqual([2]f32{ 0.25, 0.25 }, output);
}

test "single producer and consumer cursors wrap at u32 max" {
    var state: State = undefined;
    @memset(std.mem.asBytes(&state), 0);
    engine_audio_init(&state, 0);
    const near_wrap = std.math.maxInt(u32) - 1;
    state.command_read = near_wrap;
    state.command_write = near_wrap;
    state.stream_read = near_wrap;
    state.stream_write = near_wrap;
    const samples = [_]f32{ 0.5, 0.125, 0.0, -0.25, -0.125, 0.25, -0.5, 0.25 };
    try std.testing.expectEqual(4, engine_audio_write_music(&state, &samples, 4));
    try std.testing.expectEqual(1, engine_audio_command(&state, &.{ .kind = .finish_music }));
    var output: [8]f32 = undefined;
    engine_audio_mix(&state, &output, 4, 0);
    try std.testing.expectEqual(samples, output);
    try std.testing.expectEqual(2, state.stream_read);
    try std.testing.expectEqual(0, state.command_read);
}

test "a linked copy mixes what the producer queued and reports back" {
    var producer: State = undefined;
    @memset(std.mem.asBytes(&producer), 0);
    engine_audio_init(&producer, 2);
    const clip = [_]f32{ 0.25, 0.25, 0.25, 0.25 };
    try std.testing.expectEqual(0, engine_audio_register(&producer, &clip, 2));

    var renderer: State = undefined;
    @memcpy(std.mem.asBytes(&renderer), std.mem.asBytes(&producer));
    engine_audio_link_set_clip(&renderer, 0, &clip, 2);
    var sent: [2]u32 = undefined;
    engine_audio_link_cursors(&producer, &sent);

    try std.testing.expectEqual(1, engine_audio_command(&producer, &.{ .kind = .schedule, .clip = 0, .bus = .effects, .gain = 1 }));
    try std.testing.expectEqual(2, engine_audio_write_music(&producer, &.{ 0.5, 0.5, 0.5, 0.5 }, 2));
    var commands: [command_capacity]Command = undefined;
    var frames: [4]StreamFrame = undefined;
    const command_count = engine_audio_link_commands(&producer, sent[0], &commands);
    const frame_count = engine_audio_link_music(&producer, sent[1], &frames);
    engine_audio_link_push(&renderer, &commands, command_count, &frames, frame_count);

    var output: [4]f32 = undefined;
    engine_audio_mix(&renderer, &output, 2, 7);
    try std.testing.expectEqual([4]f32{ 0.75, 0.75, 0.75, 0.75 }, output);

    var status: LinkStatus = undefined;
    engine_audio_link_status(&renderer, &status);
    engine_audio_link_accept(&producer, &status);
    var playback: Playback = undefined;
    try std.testing.expectEqual(1, engine_audio_playback(&producer, &playback));
    try std.testing.expectEqual(7, playback.playback_ns);
    try std.testing.expectEqual(2, playback.next_sample);
    try std.testing.expectEqual(producer.command_write, producer.command_read);
    try std.testing.expectEqual(2, producer.stream_read);
}

test "the oldest sounding voice makes room, and a release stops only loaded clips" {
    var state: State = undefined;
    @memset(std.mem.asBytes(&state), 0);
    engine_audio_init(&state, 2);
    const long: [64]f32 = @splat(0.001);
    const fixed = engine_audio_register(&state, &long, 32);
    const loaded = engine_audio_load(&state, &long, 32);
    var output: [2]f32 = undefined;

    for (0..voice_capacity + 1) |i| {
        const clip = if (i == 0) fixed else loaded;
        try std.testing.expectEqual(1, engine_audio_command(&state, &.{ .kind = .schedule, .clip = clip, .bus = .effects, .gain = 1 }));
    }
    engine_audio_mix(&state, &output, 1, 0);
    // The first, static voice was the oldest and made room for the last.
    for (state.voices) |voice| try std.testing.expect(voice.active and voice.clip >= static_clips);

    try std.testing.expectEqual(1, engine_audio_command(&state, &.{ .kind = .schedule, .clip = fixed, .bus = .effects, .gain = 1 }));
    try std.testing.expectEqual(1, engine_audio_command(&state, &.{ .kind = .unload }));
    try std.testing.expectEqual(0, engine_audio_command(&state, &.{ .kind = .schedule, .clip = loaded, .bus = .effects, .gain = 1 }));
    engine_audio_mix(&state, &output, 1, 0);
    var sounding: u32 = 0;
    for (state.voices) |voice| sounding += @intFromBool(voice.active);
    try std.testing.expectEqual(1, sounding);
    try std.testing.expectEqual(1, state.unloaded);
}
