# Prism Vault

Restore the vault's light circuit. Approach the amber, cyan, and violet receivers in the order shown on screen. Align each receiver, then walk through the iris when it opens. Each alignment saves a checkpoint. Select **Continue** on the title screen to restore it.

| Action | Keyboard and mouse | Gamepad |
| --- | --- | --- |
| Move | W, A, S, D | Left stick |
| Look | Mouse or Q and E, with up/down arrows for pitch | Right stick |
| Align receiver | Space or Enter | South face button |
| Pause or resume | Esc | Start |
| Menu navigation | Arrow keys and Enter | D-pad or left stick, South to select, East to go back |

Settings on the title and pause menus include text size, language, volume, and keyboard or controller bindings. On macOS and Windows, Render resolution sets the internal framebuffer from 540p through 2160p without resizing the window. The selection is saved and restored at launch. Receiver alignment and the opening iris both have on-screen cues.

## Run and verify

Run these commands from the engine directory.

```sh
./engine run --project examples/prism-vault
./engine test --project examples/prism-vault --headless --json
./engine replay examples/prism-vault/replays/sealed-iris.json --project examples/prism-vault --headless --json
```

Use the same empty storage directory for the checkpoint and resume runs.

```sh
store="$(mktemp -d)"
./engine replay examples/prism-vault/replays/checkpoint.json --project examples/prism-vault --headless --storage-dir "$store" --json
./engine replay examples/prism-vault/replays/resume.json --project examples/prism-vault --headless --storage-dir "$store" --json
```

The installed macOS or Windows executable can replay the same action trace through its native window and renderer. It checks each recorded assertion and outputs the final state and frame metrics. The reported render extents are the dimensions used by the live renderer. Offscreen capture keeps its diagnostic dimensions.

```sh
prism-vault --play-actions /path/to/restore-the-vault.json --capture /path/to/vault.png --capture-frame 24
```

## Edit the room

[Vault art](art/README.md) documents the Blender export and cooked models. `project.levels.json` names the authored scene, prefab, model, and HDR sources. `levels/vault.json` owns instance transforms, collision volumes, the receiver order, and crystal tint overrides.

```sh
./engine level check --project examples/prism-vault --json
./engine level reimport --project examples/prism-vault --json
```

The build embeds content for packaged execution. During desktop development, set `RELAY_CONTENT_DIR` to the project directory or an edited copy to load its files directly.
