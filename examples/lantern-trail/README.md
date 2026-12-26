# Lantern Trail

Guide a lantern keeper through **Moss Court** and **Tidal Garden**. Collect both sparks in an area to open its arch. Passing a waystone saves the sparks already collected, and entering the next area saves its entrance. **Continue** in the title menu restores the last checkpoint.

## Play

From the engine root, run `./engine run --project examples/lantern-trail`.

| Action | Keyboard | Controller |
|---|---|---|
| Move and navigate | WASD or arrow keys | Left stick or D-pad |
| Select | Enter | South button |
| Back | Escape | East button |
| Pause or resume | P or Escape | Start or East button |

Settings include separate volume controls, English and Korean, larger text, and rebinding for the four movement keys. Save confirmations, blocked gates, and collected sparks have visual cues.

On macOS and Windows, open **Settings** from the title or pause menu and select **Render resolution**. Left and right choose between 540p, 720p, 1080p, 1440p, and 2160p. The choice applies immediately and is saved for the next launch. The renderer fits the selected 16:9 image to the window while keeping the original layout and sprite artwork. The canvas rasterizes at 768 × 432 for 540p, 1152 × 648 for 720p, and 1920 × 1080 for 1080p through 2160p. If a canvas allocation fails while switching modes, the game keeps its previous canvas and the selected output target.

## Verify

From the engine root:

```sh
./engine test --project examples/lantern-trail --headless --json
store="$(mktemp -d)"
./engine replay examples/lantern-trail/replays/checkpoint.json --project examples/lantern-trail --headless --storage-dir "$store" --json
./engine replay examples/lantern-trail/replays/resume.json --project examples/lantern-trail --headless --storage-dir "$store" --json
```

The first trace completes both areas. The second changes volume and text size, saves at the Moss Court waystone, and walks past it. The third starts a fresh process, checks the settings and exact restored position, and completes both areas. Headless runs use memory storage unless a directory is supplied.

Capture the gameplay at tick 188 with `./engine test --project examples/lantern-trail --offscreen --capture-frame 188 --capture /tmp/lantern-trail.png --json`. The desktop executable also accepts `--play-actions PATH` for a real-time version 2 replay, `--capture PATH` for its final frame, and `--record-actions PATH` for mapped actions during live play. A replay with `--background-device` renders and uses a real desktop audio device without claiming input focus. Recordings capture mapped game/menu actions. A key rebinding depends on the live physical key and is saved separately in settings.

For a desktop resolution check, use `--play-actions replays/render-resolution.json` with a fresh `--storage-dir`. The native replay output records the dimensions actually rendered in `display.render_extents`. Run `render-resolution-persist.json` and then `render-resolution-restore.json` with the same separate storage directory to verify that 1440p survives a full process restart.

Build a standalone app with `./engine build --project examples/lantern-trail --target macos` or `--target windows`. The executable includes its level data.

## Author levels

[`levels/index.json`](levels/index.json) lists scene files, prefab files, the starting spawn, and the tile legend asset. A scene contains a ground layer and a decoration layer grid, object placements, spawn points, and gate destinations. The two scenes share ember, waystone, and gate prefabs. Add another scene file to the index and link a gate to its spawn to extend the trail. A gate without a destination leads to the results screen.

The tile layer row lengths match the scene width and height. Ground symbols include water (`~`), grass (`g`), moss (`m`), path (`p`), and stone (`s`). The decoration layer includes blank (`.`), flowers (`f`), reeds (`r`), and rubble (`b`). Coordinates are in pixels, with 16 pixels per tile, with positive Y down. The camera, layered atlas, and walk animation are implemented in Rust. Scene and prefab edits take effect on the next launch.
