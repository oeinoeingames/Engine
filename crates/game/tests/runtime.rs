use engine::{
    assets::{encode, id, Asset, Kind, PackError, ReadAt},
    host::{Application, Flow},
    memory::{MemorySample, MIB},
};
use game::{Button, Chart, Config, Content, Event, Replay, Screen, Session, StreamedProject};
use std::{cell::Cell, rc::Rc};

struct Counter<'a> {
    data: &'a [u8],
    bytes: Rc<Cell<usize>>,
}
impl ReadAt for Counter<'_> {
    fn read_exact_at(&mut self, offset: usize, output: &mut [u8]) -> Result<(), PackError> {
        self.bytes.set(self.bytes.get() + output.len());
        self.data.read_exact_at(offset, output)
    }
}
#[test]
fn one_minute_song_uses_only_a_short_window() {
    let config = serde_json::to_vec(&Config::default()).unwrap();
    let mut chart = Chart::demo();
    chart.duration = 48000 * 60;
    let chart = serde_json::to_vec(&chart).unwrap();
    let mut song = vec![0u8; 48000 * 60 * 8];
    song[0..4].copy_from_slice(&0.75f32.to_le_bytes());
    let data = encode(&mut [
        Asset::data("config", Kind::Json, &config),
        Asset::data("chart", Kind::Json, &chart),
        Asset::data("music", Kind::Music, &song),
    ])
    .unwrap();
    let bytes = Rc::new(Cell::new(0));
    let mut stream = StreamedProject::open(
        Counter {
            data: &data,
            bytes: bytes.clone(),
        },
        data.len(),
        32 * MIB,
    )
    .unwrap();
    let content = stream.content().unwrap();
    assert!(bytes.get() < 16384);
    let replay = game::perfect(&content, 42);
    let (mut session, mut audio) = Session::new(content, &[], 42, Some(replay), false).unwrap();
    session.advance_script(24000);
    let mut pcm = [0.; 1600];
    audio.mix(&mut pcm, 0);
    assert!(bytes.get() < 100 * 1024);
    assert_eq!(pcm[0], 0.5625);
    assert_eq!(session.audio_underruns(), 0);
}
#[test]
fn oversized_background_is_skipped_before_allocation() {
    let config = serde_json::to_vec(&Config::default()).unwrap();
    let chart = serde_json::to_vec(&Chart::demo()).unwrap();
    let big = vec![9u8; 1600 * 1000 * 4];
    let small = vec![7u8; 800 * 500 * 4];
    let data = encode(&mut [
        Asset::data("config", Kind::Json, &config),
        Asset::data("chart", Kind::Json, &chart),
        Asset {
            id: id("background"),
            kind: Kind::Texture,
            level: 0,
            width: 1600,
            height: 1000,
            bytes: &big,
        },
        Asset {
            id: id("background"),
            kind: Kind::Texture,
            level: 1,
            width: 800,
            height: 500,
            bytes: &small,
        },
    ])
    .unwrap();
    let bytes = Rc::new(Cell::new(0));
    let stream = StreamedProject::open(
        Counter {
            data: &data,
            bytes: bytes.clone(),
        },
        data.len(),
        32 * MIB,
    )
    .unwrap();
    assert_eq!(stream.loaded_mip(), Some(1));
    assert!(bytes.get() < 2 * MIB);
    let stream = StreamedProject::open(data.as_slice(), data.len(), 256 * MIB).unwrap();
    assert_eq!(stream.loaded_mip(), Some(0));
}
#[cfg(feature = "3d")]
#[test]
fn transition_cache_reclaims_on_pressure_and_shrinks_shadow_map() {
    let mut trace = Replay::empty(24000, 4);
    trace.events.push(Event {
        sample: 800,
        action: Button::ToggleStage,
    });
    trace.events.push(Event {
        sample: 1600,
        action: Button::ToggleStage,
    });
    let (mut s, _) = Session::new(Content::demo(), &[], 42, Some(trace), true).unwrap();
    s.advance_script(0);
    s.draw();
    let original = s.picture().overlay.unwrap().bytes().to_vec();
    s.advance_script(800);
    s.draw();
    let stage = s.picture().world.unwrap();
    assert!(stage.0.vertex_count > 0);
    assert_eq!(stage.0.shadow_size, 1024);
    assert!(s.cache_stats().0 > 0);
    s.memory_sample(MemorySample {
        physical: 4096 * MIB,
        available: 15 * MIB,
        footprint: 200 * MIB,
    });
    s.draw();
    assert_eq!(s.cache_stats(), (0, 0, 1));
    assert_eq!(s.picture().world.unwrap().0.shadow_size, 256);
    s.advance_script(1600);
    s.draw();
    assert!(s.picture().world.is_none());
    assert_eq!(s.picture().overlay.unwrap().bytes().len(), original.len());
    assert_eq!(s.snapshot().screen, Screen::Title);
}
#[test]
fn impossible_offset_and_early_exit_fail_closed() {
    let mut content = Content::demo();
    content.chart.duration = 48000;
    content.chart.notes = vec![(43200, 0)];
    content.config.offset_samples = -24000;
    assert!(content.validate().is_err());
    let mut replay = Replay::empty(2000, 42);
    replay.events.push(Event {
        sample: 0,
        action: Button::Quit,
    });
    let (mut s, _) = Session::new(Content::demo(), &[], 42, Some(replay), false).unwrap();
    assert_eq!(s.advance_script(0), Flow::Error);
    assert_eq!(s.failure.unwrap().field, "quit");
}

#[test]
fn different_games_or_charts_do_not_share_the_bundled_save_slot() {
    let mut content = Content::demo();
    assert_eq!(content.save_slot(), 0);
    content.config.title = "Another project".into();
    let game = content.save_slot();
    assert_ne!(game, 0);
    content.config.render = game::Render::Stage;
    assert_eq!(content.save_slot(), game);
    content.chart.name.push_str(" remix");
    assert_ne!(content.save_slot(), game);
    content.config.title = "Night Relay".into();
    assert_ne!(content.save_slot(), 0);
}

#[test]
fn bounded_recording_does_not_export_an_incomplete_input_stream() {
    let content = Content::demo();
    let trace = game::perfect(&content, 42);
    let (mut s, _) = Session::new(content, &[], 42, Some(trace), false).unwrap();
    s.record_limited(42, 1);
    assert_eq!(s.advance_script(24000), Flow::Present);
    assert_eq!(s.snapshot().screen, Screen::Playing);
    assert!(s.take_recording().is_none());
}
