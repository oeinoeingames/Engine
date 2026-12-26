# Prism Vault art

The original Prism Vault geometry, materials, animations and HDR panorama were
created for this example by `make-prism-vault.py` using Blender 5.3.1. The
generator uses hand-authored profiles, primitives and material values. The HDR
panorama is synthesized from three area emitters. The art uses no external
models, textures or lighting images.

From the engine root, regenerate the Blender exports and cook the runtime
models with these commands.

```sh
blender --background --factory-startup --python-exit-code 1 --python examples/prism-vault/art/make-prism-vault.py
./engine model examples/prism-vault/art/prism-vault.glb --environment examples/prism-vault/art/vault.hdr --intensity 1.6 --out examples/prism-vault/assets/prism-vault.rmodel --json
./engine model examples/prism-vault/art/prism.glb --out examples/prism-vault/assets/prism.rmodel --json
./engine model examples/prism-vault/art/gate.glb --out examples/prism-vault/assets/gate.rmodel --json
```

To review the art without changing the project files, append
`-- --preview --blend /tmp/prism-vault-art` to the Blender command. This saves a
room render and an editable Blender scene with the architectural objects still
separate, alongside the GLB and HDR exports. The prism and gate GLBs contain
their animation clips and import independently into Blender.

The game uses Y up, with the player starting on the positive Z side of the
room. The prism model uses the top of a plinth as its origin, with the
`Idle` and `Aligned` looping clips. The gate uses a floor-level origin along
the negative Z wall, with the one-shot `Open` clip. The slatted roof aperture
lets the directional light cast visible shadows along the aisle. The room's mesh
materials use constant PBR values, so the three models share the renderer
without texture atlas bindings.
