//! Browser player for data-driven projects. The page supplies game.pak.
#[cfg(target_family = "wasm")]
mod player {
    use engine::{
        assets::{PackError, ReadAt},
        host::{run, Options},
        memory::MIB,
        storage::Storage,
    };
    use game::{Content, Session, StreamedProject};
    use std::ffi::CString;

    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn engine_asset_size() -> u32;
        fn engine_asset_read(offset: u32, data: *mut u8, count: u32) -> i32;
    }
    struct Page;
    impl ReadAt for Page {
        fn read_exact_at(&mut self, offset: usize, dst: &mut [u8]) -> Result<(), PackError> {
            // SAFETY: the page checks the range and writes exactly dst.len() bytes.
            match unsafe { engine_asset_read(offset as u32, dst.as_mut_ptr(), dst.len() as u32) } {
                0 => Ok(()),
                _ => Err(PackError::Io),
            }
        }
    }

    pub fn main() -> Result<(), String> {
        // SAFETY: a plain value crosses the boundary.
        let size = unsafe { engine_asset_size() } as usize;
        let mut stream;
        let content = if size == 0 {
            Content::demo()
        } else {
            stream = StreamedProject::open(Page, size, 2048 * MIB)?;
            stream.content()?
        };
        let store = Storage::open(&content.storage_name(), 1024 * 1024)
            .map_err(|e| format!("opening saved progress: {e:?}"))?;
        let save = store.get("score").unwrap_or_default().to_vec();
        let display = content.config.display.clone();
        let title = CString::new(content.config.title.clone()).map_err(|e| e.to_string())?;
        let (mut session, mut audio) = Session::new(content, &save, 42, None, true)?;
        let mut store = store;
        session.save_writer = Some(Box::new(move |s| {
            let bytes = serde_json::to_vec(s).map_err(|e| e.to_string())?;
            store
                .put("score", &bytes)
                .map_err(|e| format!("saving progress: {e:?}"))
        }));
        let options = Options {
            title: &title,
            debug_view: display.view_id().unwrap_or(0),
            exposure_ev: display.exposure_ev,
            ..Default::default()
        };
        run(&mut session, &mut audio, options)
            .map(|_| ())
            .map_err(|code| format!("the browser host failed with code {code}"))
    }
}

fn main() {
    #[cfg(target_family = "wasm")]
    if let Err(error) = player::main() {
        panic!("{error}");
    }
    #[cfg(not(target_family = "wasm"))]
    eprintln!("build this player with ./engine build --target web");
}
